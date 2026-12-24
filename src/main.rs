use autotoc::{
    extract::{ExtractionBackend, PopplerBackend},
    infer,
    ir::{Candidate, Document},
    layout, ocr,
    outline_writer::{self, ExistingOutlineMode},
    outlines,
    output::Pending,
    page_labels,
    pdfium_extract::PdfiumBackend,
    policy, preview, sidecar,
    toc_links::{self, TocLinkMode, TocLinkStyle},
    validate,
};
use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};
use lopdf::Document as PdfDocument;
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{self, IsTerminal, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU8, Ordering},
    time::Instant,
};

const CLAP_STYLES: clap::builder::styling::Styles = clap::builder::styling::Styles::styled()
    .header(clap::builder::styling::AnsiColor::Cyan.on_default().bold())
    .usage(clap::builder::styling::AnsiColor::Cyan.on_default().bold())
    .literal(clap::builder::styling::AnsiColor::Green.on_default().bold())
    .placeholder(clap::builder::styling::AnsiColor::Cyan.on_default())
    .error(clap::builder::styling::AnsiColor::Red.on_default().bold())
    .invalid(clap::builder::styling::AnsiColor::Yellow.on_default());

#[derive(Clone, Copy, Debug, ValueEnum)]
enum OutputColor {
    Auto,
    Always,
    Never,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum InferFormat {
    Json,
    Ir,
    Tree,
    Jsonl,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum TocLinksFormat {
    Json,
    Summary,
}

static COLOR_MODE: AtomicU8 = AtomicU8::new(0);

fn configure_color(mode: OutputColor) {
    COLOR_MODE.store(
        match mode {
            OutputColor::Auto => 0,
            OutputColor::Always => 1,
            OutputColor::Never => 2,
        },
        Ordering::Relaxed,
    );
}

fn color_enabled(stderr: bool) -> bool {
    match COLOR_MODE.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => {
            std::env::var_os("NO_COLOR").is_none()
                && if stderr {
                    io::stderr().is_terminal()
                } else {
                    io::stdout().is_terminal()
                }
        }
    }
}

fn paint(text: impl std::fmt::Display, code: &str, stderr: bool) -> String {
    if color_enabled(stderr) {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

fn styled_preview(value: &str) -> String {
    if !color_enabled(false) {
        return value.to_owned();
    }
    value
        .replace("  high", &format!("  {}", paint("high", "32;1", false)))
        .replace("  medium", &format!("  {}", paint("medium", "33;1", false)))
        .replace("  low", &format!("  {}", paint("low", "31;1", false)))
}

fn parse_cli() -> Cli {
    let arguments: Vec<_> = std::env::args_os().collect();
    let requested = arguments.iter().enumerate().find_map(|(index, value)| {
        let value = value.to_string_lossy();
        value
            .strip_prefix("--color=")
            .map(ToOwned::to_owned)
            .or_else(|| {
                (value == "--color")
                    .then(|| arguments.get(index + 1)?.to_str().map(ToOwned::to_owned))
                    .flatten()
            })
    });
    let choice = match requested.as_deref() {
        Some("always") => clap::ColorChoice::Always,
        Some("never") => clap::ColorChoice::Never,
        _ if std::env::var_os("NO_COLOR").is_some() => clap::ColorChoice::Never,
        _ => clap::ColorChoice::Auto,
    };
    let matches = Cli::command().color(choice).get_matches_from(arguments);
    Cli::from_arg_matches(&matches).unwrap_or_else(|error| error.exit())
}

#[derive(Parser)]
#[command(version, about, styles = CLAP_STYLES, after_help = "\
Try a read-only preview first
  autotoc preview book.pdf --pages 1-20
  autotoc generate book.pdf --toc-links --dry-run

Write bookmarks to a new PDF
  autotoc generate book.pdf --output book_tagged.pdf --sidecar book.jsonl

Use 'autotoc <COMMAND> --help' for options. OCR requires explicit authorization.")]
struct Cli {
    /// Control terminal colors. Auto leaves redirected output plain.
    #[arg(long, global = true, value_enum, default_value = "auto")]
    color: OutputColor,
    #[command(subcommand)]
    command: Command,
}

#[derive(Args, Clone, Default, PartialEq)]
struct PolicyArgs {
    /// Choose navigation. Defaults to publisher for PDFs and keeps saved IR selections when applicable.
    #[arg(long,value_parser=["minimal","publisher","detailed","custom"])]
    policy: Option<String>,
    /// Limit visible depth after normalizing partial-page ranges (1 for roots only).
    #[arg(long,value_parser=clap::value_parser!(u8).range(1..))]
    max_depth: Option<u8>,
    /// Include a detected document title.
    #[arg(long)]
    include_title: bool,
    /// Include a detected abstract.
    #[arg(long)]
    include_abstract: bool,
    /// Bookmark the printed contents page independently of clickable rows.
    #[arg(long)]
    include_contents: bool,
    /// Omit the References or Bibliography heading.
    #[arg(long)]
    exclude_references: bool,
    /// Keep appendix headings and omit their subsections.
    #[arg(long)]
    exclude_appendix_details: bool,
    /// Omit headings classified as unnumbered displays.
    #[arg(long)]
    exclude_unnumbered: bool,
}

impl PolicyArgs {
    fn name(&self) -> &str {
        self.policy.as_deref().unwrap_or("publisher")
    }

    /// Saved selections can include reviewed decisions. Recompute them only
    /// when an explicit policy override is provided.
    fn select_ir<'a>(
        &'a self,
        document: &'a Document,
    ) -> Result<(&'a str, Vec<Candidate>), String> {
        if self == &Self::default() {
            Ok((&document.policy, policy::reviewed(&document.candidates)))
        } else {
            Ok((self.name(), self.select(&document.raw_candidates)?))
        }
    }

    fn resolve(&self) -> Result<(policy::Policy, policy::Options), String> {
        let selected = policy::Policy::parse(self.name())?;
        let mut options = policy::Options::defaults(selected);
        options.max_depth = self.max_depth;
        options.include_title |= self.include_title;
        options.include_abstract |= self.include_abstract;
        options.include_contents |= self.include_contents;
        options.include_references &= !self.exclude_references;
        options.include_appendix_details &= !self.exclude_appendix_details;
        options.include_unnumbered &= !self.exclude_unnumbered;
        Ok((selected, options))
    }

    fn select(&self, candidates: &[Candidate]) -> Result<Vec<Candidate>, String> {
        let (name, options) = self.resolve()?;
        Ok(policy::select_with_options(candidates, name, &options))
    }
}

#[derive(Subcommand)]
enum Command {
    /// Inspect PDF metadata, page labels, encryption, structure tree, and existing outlines.
    Inspect {
        input_pdf: PathBuf,
        /// Include the existing PDF bookmark outline in the JSON output.
        #[arg(long)]
        outline: bool,
    },
    /// Extract raw visual lines and geometry as JSON.
    Extract {
        input_pdf: PathBuf,
        /// One-based PDF pages to analyze, e.g. 5, 1-10, 10-, or all.
        #[arg(long, default_value = "1-10")]
        pages: String,
        /// Stop extraction after this many visual lines.
        #[arg(long, default_value_t = 1_000_000)]
        max_lines: usize,
        /// Auto tries PDFium first, then Poppler's pdftohtml.
        #[arg(long, default_value = "auto", value_parser = ["auto", "pdfium", "poppler"])]
        backend: String,
        /// Render low-resolution pages with PDFium to measure ink inside text boxes.
        #[arg(long)]
        visual_evidence: bool,
    },
    /// Infer heading candidates without modifying the PDF.
    Infer {
        input_pdf: PathBuf,
        /// One-based PDF pages to analyze, e.g. 5, 1-10, 10-, or all.
        #[arg(long, default_value = "1-10")]
        pages: String,
        /// Stop extraction after this many visual lines.
        #[arg(long, default_value_t = 1_000_000)]
        max_lines: usize,
        /// Auto tries PDFium first, then Poppler's pdftohtml.
        #[arg(long, default_value = "auto", value_parser = ["auto", "pdfium", "poppler"])]
        backend: String,
        /// Render low-resolution pages with PDFium to measure ink inside text boxes.
        #[arg(long)]
        visual_evidence: bool,
        /// Choose raw candidates (json), reusable review data (ir), a tree, or a JSONL sidecar.
        #[arg(long, value_enum, default_value = "json")]
        format: InferFormat,
        /// Apply navigation policy when emitting --format json (ir, tree, and jsonl always apply policy).
        #[arg(long)]
        apply_policy: bool,
        #[command(flatten)]
        policy: PolicyArgs,
    },
    /// Inspect printed Table of Contents entries and resolved clickable link targets (read-only).
    TocLinks {
        input_pdf: PathBuf,
        /// Page range to extract (e.g. 1-30, 5, or all). Defaults to all pages.
        #[arg(long, default_value = "all")]
        pages: String,
        /// Stop extraction after this many visual lines.
        #[arg(long, default_value_t = 1_000_000)]
        max_lines: usize,
        /// Auto tries PDFium first, then Poppler's pdftohtml.
        #[arg(long, default_value = "auto", value_parser = ["auto", "pdfium", "poppler"])]
        backend: String,
        /// Emit a JSON plan with rectangles or a readable list of destinations and misses.
        #[arg(long, value_enum, default_value = "json")]
        format: TocLinksFormat,
    },
    /// Report PDFium image, figure, form, table, and sidebar regions.
    Layout {
        input_pdf: PathBuf,
        /// One-based PDF pages to analyze, e.g. 5, 1-10, 10-, or all.
        #[arg(long, default_value = "1-10")]
        pages: String,
        /// Stop extraction after this many visual lines.
        #[arg(long, default_value_t = 1_000_000)]
        max_lines: usize,
    },
    /// Emit primary and alternate reading-order sequences.
    ReadingOrder {
        input_pdf: PathBuf,
        /// One-based PDF pages to analyze, e.g. 5, 1-10, 10-, or all.
        #[arg(long, default_value = "1-10")]
        pages: String,
        /// Stop extraction after this many visual lines.
        #[arg(long, default_value_t = 1_000_000)]
        max_lines: usize,
        /// Auto tries PDFium first, then Poppler's pdftohtml.
        #[arg(long, default_value = "auto", value_parser = ["auto", "pdfium", "poppler"])]
        backend: String,
    },
    /// Validate an autotoc-ir-v1 JSON document (use - to read from stdin).
    Validate { ir_json: PathBuf },
    /// Print a compact outline tree from an IR document (or - for stdin) or directly from a PDF.
    Preview {
        /// Path to an autotoc-ir-v1 JSON file, - for stdin, or a PDF file.
        input: PathBuf,
        /// Page range when previewing a PDF directly (e.g. 1-20 or all).
        #[arg(long, default_value = "1-20")]
        pages: String,
        /// Stop extraction after this many visual lines.
        #[arg(long, default_value_t = 1_000_000)]
        max_lines: usize,
        /// Auto tries PDFium first, then Poppler's pdftohtml.
        #[arg(long, default_value = "auto", value_parser = ["auto", "pdfium", "poppler"])]
        backend: String,
        /// Render low-resolution pages with PDFium to measure ink inside text boxes.
        #[arg(long)]
        visual_evidence: bool,
        #[command(flatten)]
        policy: PolicyArgs,
    },
    /// Recompute navigation from raw IR detections (publisher by default, - for stdin).
    Policy {
        ir_json: PathBuf,
        #[command(flatten)]
        policy: PolicyArgs,
    },
    /// Write a JSONL navigation sidecar from existing IR (use - for stdin input or stdout output).
    Sidecar {
        ir_json: PathBuf,
        /// New JSONL file or - for stdout.
        #[arg(long)]
        output: PathBuf,
        #[command(flatten)]
        policy: PolicyArgs,
    },
    /// Apply reviewed bookmarks to the matching source PDF (use - for stdin IR).
    GenerateFromIr {
        ir_json: PathBuf,
        input_pdf: PathBuf,
        /// New PDF path. Existing files are never overwritten.
        #[arg(long)]
        output: PathBuf,
        #[command(flatten)]
        policy: PolicyArgs,
        /// Replace existing bookmarks in the output copy.
        #[arg(long)]
        replace_existing: bool,
        /// Keep the original bookmarks if present.
        #[arg(long)]
        preserve_existing: bool,
        /// Keep existing bookmarks and add missing headings.
        #[arg(long)]
        merge_existing: bool,
    },
    /// Infer structure and write a new PDF with bookmarks and optional clickable in-page TOC links.
    Generate {
        input_pdf: PathBuf,
        /// New PDF path. Defaults to <input>_tagged.pdf next to the source.
        #[arg(long)]
        output: Option<PathBuf>,
        /// Analyze 5, 1-10, 10-, or all (default). The output retains every page.
        #[arg(long)]
        pages: Option<String>,
        #[command(flatten)]
        policy: PolicyArgs,
        /// Replace existing bookmarks in the output copy.
        #[arg(long)]
        replace_existing: bool,
        /// Keep the original bookmarks if present.
        #[arg(long)]
        preserve_existing: bool,
        /// Keep existing bookmarks and add missing headings.
        #[arg(long)]
        merge_existing: bool,
        /// Make resolvable printed contents entries clickable.
        #[arg(long)]
        toc_links: bool,
        /// Preserve existing links or replace links overlapping the resolved rows.
        #[arg(long, default_value = "add-missing", value_parser = ["add-missing","replace"])]
        toc_link_mode: String,
        /// Set the appearance of new clickable rows.
        #[arg(long, default_value = "hidden", value_parser = ["hidden","box","underline"])]
        toc_link_style: String,
        /// Plan bookmarks and TOC links without writing any output PDF or sidecar file.
        #[arg(long)]
        dry_run: bool,
        /// Emit a machine-readable JSON summary report on stdout.
        #[arg(long)]
        json: bool,
        /// Write a JSONL navigation sidecar (use - to write JSONL to stdout).
        #[arg(long)]
        sidecar: Option<PathBuf>,
        /// Plan OCR for textless scans (auto) or the entire selected range (force).
        #[arg(long, default_value = "never", value_parser=["never","auto","force"])]
        ocr: String,
        /// Authorize local OCRmyPDF for up to 50 target pages. Ignored by --dry-run.
        #[arg(long)]
        run_ocr: bool,
        /// Maximum time to wait for OCRmyPDF in seconds.
        #[arg(long, default_value_t = 300, value_parser=clap::value_parser!(u64).range(1..))]
        ocr_timeout: u64,
        /// Limit the temporary OCR output PDF in MiB.
        #[arg(long, default_value_t = 2048, value_parser=clap::value_parser!(u64).range(1..))]
        ocr_max_temp_mib: u64,
        /// OCR worker count from 1 to 8. Digital extraction is unaffected.
        #[arg(long, default_value_t = 1, value_parser=clap::value_parser!(u8).range(1..=8))]
        ocr_jobs: u8,
        /// Stop extraction after this many visual lines.
        #[arg(long, default_value_t = 1_000_000)]
        max_lines: usize,
        /// Auto tries PDFium first, then Poppler's pdftohtml.
        #[arg(long, default_value = "auto", value_parser = ["auto", "pdfium", "poppler"])]
        backend: String,
        /// Render low-resolution pages with PDFium to measure ink inside text boxes.
        #[arg(long)]
        visual_evidence: bool,
    },
}

#[derive(Serialize)]
struct Inspection {
    pdf: String,
    version: String,
    page_count: usize,
    encrypted: bool,
    has_signature: bool,
    has_outline: bool,
    outline_count: usize,
    has_struct_tree: bool,
    page_labels: BTreeMap<u32, String>,
    pdfium_available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    outline: Option<Vec<outlines::Entry>>,
}

#[derive(Serialize)]
struct ReadingLine<'a> {
    id: String,
    page: u32,
    text: &'a str,
    x0: f64,
    top: f64,
}

#[derive(Serialize)]
struct ReadingOrderReport<'a> {
    schema_version: &'static str,
    ambiguous: bool,
    lines: Vec<ReadingLine<'a>>,
    primary: Vec<String>,
    alternatives: Vec<Vec<String>>,
}

#[derive(Serialize)]
struct GenerateSummary {
    schema_version: &'static str,
    input_pdf: String,
    output_pdf: String,
    dry_run: bool,
    pages: [u32; 2],
    policy: String,
    bookmarks_planned: usize,
    selected_count: usize,
    low_confidence_count: usize,
    ambiguous_level_count: usize,
    page_only_count: usize,
    bookmarks_written: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    ocr_pages: Vec<u32>,
    outline_preserved: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    sidecar: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    toc_links: Option<toc_links::TocLinkWriteReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    toc_link_plan: Option<TocLinkPlanSummary>,
}

#[derive(Serialize)]
struct TocLinkPlanSummary {
    toc_pages: Vec<u32>,
    arabic_page_offset: Option<i64>,
    arabic_ranges: Vec<autotoc::folios::FolioRange>,
    roman_page_offset: Option<i64>,
    parsed_count: usize,
    resolved_count: usize,
    existing_links_count: usize,
    unresolved_count: usize,
}

fn read_ir(path: &Path) -> Result<Document, String> {
    let text = if path == Path::new("-") {
        let mut buffer = String::new();
        io::stdin()
            .read_to_string(&mut buffer)
            .map_err(|error| error.to_string())?;
        buffer
    } else {
        fs::read_to_string(path).map_err(|error| error.to_string())?
    };
    let document: Document =
        serde_json::from_str(&text).map_err(|error| format!("invalid IR JSON: {error}"))?;
    let errors = validate::document(&document);
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    Ok(document)
}

/// Compute the review fingerprint over the same bytes parsed for metadata.
/// Other commands avoid the hash entirely.
fn load_for_review(input: &Path) -> Result<(PdfDocument, String), String> {
    use sha2::{Digest, Sha256};
    let bytes = fs::read(input).map_err(|e| format!("cannot read {}: {e}", input.display()))?;
    let pdf = PdfDocument::load_mem(&bytes).map_err(|e| format!("cannot read PDF: {e}"))?;
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(&bytes) {
        write!(&mut hex, "{byte:02x}").expect("writing to a String cannot fail");
    }
    Ok((pdf, hex))
}

fn reviewed_source(document: &Document, input: &Path) -> Result<PdfDocument, String> {
    if let Some(expected) = document.extra.get("source_sha256") {
        let (pdf, actual) = load_for_review(input)?;
        if expected.as_str() != Some(&actual) {
            return Err("IR source PDF has changed or does not match. Run infer again before applying this review".into());
        }
        return Ok(pdf);
    }
    // Older Rust and Python producers have a path but no fingerprint.
    if Path::new(&document.pdf) != input
        && !matches!((Path::new(&document.pdf).canonicalize(),input.canonicalize()), (Ok(a),Ok(b)) if a==b)
    {
        return Err("IR source PDF does not match input PDF".into());
    }
    PdfDocument::load(input).map_err(|error| error.to_string())
}

fn pdf_page_count(input: &Path) -> Result<u32, String> {
    let pdf = PdfDocument::load(input).map_err(|error| error.to_string())?;
    page_count(&pdf)
}

fn page_count(pdf: &PdfDocument) -> Result<u32, String> {
    let count = pdf.get_pages().len() as u32;
    if count == 0 {
        return Err("PDF has 0 pages".into());
    }
    Ok(count)
}

/// Serialize large extraction/IR results directly to a buffered pipe.
/// Early closure by consumers such as head is a successful handoff.
fn json_stdout(value: &impl Serialize) -> Result<(), String> {
    let mut output = io::BufWriter::new(io::stdout().lock());
    let result = serde_json::to_writer_pretty(&mut output, value)
        .map_err(io::Error::from)
        .and_then(|()| output.write_all(b"\n"))
        .and_then(|()| output.flush());
    match result {
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(e.to_string()),
        _ => Ok(()),
    }
}

fn println_stdout(text: &str) -> Result<(), String> {
    let mut stdout = io::stdout().lock();
    if let Err(error) = writeln!(stdout, "{text}") {
        if error.kind() == io::ErrorKind::BrokenPipe {
            return Ok(());
        }
        return Err(error.to_string());
    }
    Ok(())
}

fn parse_page_range(value: &str, total_pages: Option<u32>) -> Result<(u32, u32), String> {
    let trimmed = value.trim();
    if trimmed.eq_ignore_ascii_case("all") {
        let total = total_pages.ok_or("cannot resolve --pages all without PDF page count")?;
        return Ok((1, total.max(1)));
    }
    if let Some((first, last)) = trimmed.split_once('-') {
        let first_num = first
            .trim()
            .parse::<u32>()
            .map_err(|error| format!("invalid start page in '{value}': {error}"))?;
        let mut last_num = if last.trim().is_empty() {
            total_pages.ok_or("open-ended page range requires PDF page count")?
        } else {
            last.trim()
                .parse::<u32>()
                .map_err(|error| format!("invalid end page in '{value}': {error}"))?
        };
        if first_num == 0 || last_num < first_num {
            return Err("pages must be 1-based and ascending (e.g. 1-10, 5, or all)".into());
        }
        if let Some(total) = total_pages {
            if first_num > total {
                return Err(format!(
                    "requested start page {first_num}, but the PDF has {total} pages"
                ));
            }
            last_num = last_num.min(total);
        }
        return Ok((first_num, last_num));
    }
    let single = trimmed
        .parse::<u32>()
        .map_err(|_| "pages must look like 1-10, 5, 10-, or all".to_string())?;
    if single == 0 {
        return Err("page number must be >= 1".into());
    }
    if let Some(total) = total_pages
        && single > total
    {
        return Err(format!(
            "requested page {single}, but the PDF has {total} pages"
        ));
    }
    Ok((single, single))
}

fn resolve_page_range_for_pdf(value: &str, input: &Path) -> Result<(u32, u32), String> {
    let trimmed = value.trim();
    let needs_total = trimmed.eq_ignore_ascii_case("all")
        || trimmed
            .split_once('-')
            .is_some_and(|(_, last)| last.trim().is_empty());
    let total = if needs_total {
        Some(pdf_page_count(input)?)
    } else {
        None
    };
    parse_page_range(trimmed, total)
}

fn extract_pdf(
    input: &Path,
    first: u32,
    last: u32,
    backend: &str,
    max_lines: usize,
) -> Result<Vec<autotoc::extract::RawLine>, String> {
    let poppler = || {
        let result = PopplerBackend {
            max_lines: Some(max_lines),
        }
        .extract(input, first, last);
        if result.is_err()
            && let Ok(count) = pdf_page_count(input)
            && first > count
        {
            return Err(format!(
                "requested start page {first}, but the PDF has {count} pages"
            ));
        }
        result
    };
    match backend {
        "poppler" => poppler(),
        "pdfium" => {
            let library = PdfiumBackend::discover().ok_or(
                "PDFium library not found; run scripts/bootstrap_pdfium_macos.sh or set AUTOTOC_PDFIUM_LIB",
            )?;
            PdfiumBackend {
                library,
                max_lines: Some(max_lines),
            }
            .extract(input, first, last)
        }
        "auto" => {
            if let Some(library) = PdfiumBackend::discover() {
                match (PdfiumBackend {
                    library,
                    max_lines: Some(max_lines),
                })
                .extract(input, first, last)
                {
                    Ok(lines) => Ok(lines),
                    Err(error) => {
                        if error.contains("but the PDF has")
                            || error.contains("memory guard")
                            || error.contains("nesting limit")
                        {
                            return Err(error);
                        }
                        eprintln!(
                            "{} PDFium extraction failed ({error}); falling back to Poppler",
                            paint("warning:", "33;1", true)
                        );
                        poppler()
                    }
                }
            } else {
                poppler()
            }
        }
        other => Err(format!("unknown extraction backend: {other}")),
    }
}

fn add_visual_evidence(
    input: &Path,
    lines: &mut [autotoc::extract::RawLine],
    backend: &str,
) -> Result<(), String> {
    if backend == "poppler" {
        return Err("--visual-evidence requires PDFium or the auto backend".into());
    }
    let library = PdfiumBackend::discover()
        .ok_or("PDFium library not found; visual evidence is unavailable")?;
    PdfiumBackend {
        library,
        max_lines: None,
    }
    .annotate_ink_density(input, lines)
}

fn default_output(input: &Path) -> PathBuf {
    let stem = input
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("document");
    input.with_file_name(format!("{stem}_tagged.pdf"))
}

fn write_sidecar(
    output: &Path,
    candidates: &[Candidate],
    policy_name: &str,
    last_page: u32,
) -> Result<(), String> {
    if output == Path::new("-") {
        let records = sidecar::records_through(candidates, policy_name, last_page);
        let mut stdout = io::stdout().lock();
        for record in records {
            let line = serde_json::to_string(&record).map_err(|error| error.to_string())?;
            if let Err(error) = writeln!(stdout, "{line}") {
                if error.kind() == io::ErrorKind::BrokenPipe {
                    return Ok(());
                }
                return Err(error.to_string());
            }
        }
        return Ok(());
    }
    stage_sidecar(output, candidates, policy_name, last_page)?.publish()
}

fn stage_sidecar(
    output: &Path,
    candidates: &[Candidate],
    policy_name: &str,
    last_page: u32,
) -> Result<Pending, String> {
    Pending::stage(output, |file| {
        for record in sidecar::records_through(candidates, policy_name, last_page) {
            serde_json::to_writer(&mut *file, &record).map_err(|error| error.to_string())?;
            file.write_all(b"\n").map_err(|error| error.to_string())?;
        }
        Ok(())
    })
}

fn add_page_labels(candidates: &mut [Candidate], labels: &BTreeMap<u32, String>) {
    for candidate in candidates {
        if let Some(label) = labels.get(&candidate.page) {
            candidate.extra.insert(
                "page_label".into(),
                serde_json::Value::String(label.clone()),
            );
        }
    }
}

fn build_ir_document(
    input_pdf: &Path,
    pages: (u32, u32),
    lines: &[autotoc::extract::RawLine],
    raw_candidates: Vec<Candidate>,
    selected_candidates: Vec<Candidate>,
    policy_args: &PolicyArgs,
    runtime_seconds: f64,
) -> Result<Document, String> {
    let (first, last) = pages;
    let (active_policy, options) = policy_args.resolve()?;
    let toc_regions = toc_links::detect_toc_regions(lines);
    let mut page_roles = serde_json::Map::new();
    for p in first..=last {
        page_roles.insert(
            p.to_string(),
            serde_json::Value::String(
                if toc_regions.contains_key(&p) {
                    "toc"
                } else {
                    "body"
                }
                .into(),
            ),
        );
    }
    let mut extra = BTreeMap::new();
    extra.insert("line_count".into(), serde_json::Value::from(lines.len()));
    extra.insert(
        "policy_options".into(),
        serde_json::json!({
            "max_depth": options.max_depth,
            "include_title": options.include_title,
            "include_abstract": options.include_abstract,
            "include_contents": options.include_contents,
            "include_references": options.include_references,
            "include_appendix_details": options.include_appendix_details,
            "include_unnumbered": options.include_unnumbered,
        }),
    );
    extra.insert("page_roles".into(), serde_json::Value::Object(page_roles));
    extra.insert(
        "performance".into(),
        serde_json::json!({
            "runtime_seconds": (runtime_seconds * 1000.0).round() / 1000.0,
            "peak_memory_mb": 0.0,
        }),
    );

    let mut document = Document {
        schema_version: "autotoc-ir-v1".into(),
        pdf: input_pdf.to_string_lossy().into_owned(),
        pages: [first, last],
        policy: policy_args.name().to_owned(),
        words: vec![],
        style_runs: vec![],
        multiline_blocks: vec![],
        candidates: selected_candidates,
        raw_candidates,
        extra,
    };
    document.add_layout_metadata(lines);
    document.add_review_metadata(active_policy, &options);
    Ok(document)
}

fn existing_mode(
    replace: bool,
    preserve: bool,
    merge: bool,
) -> Result<ExistingOutlineMode, String> {
    if [replace, preserve, merge]
        .into_iter()
        .filter(|value| *value)
        .count()
        > 1
    {
        return Err("existing-outline options are mutually exclusive".into());
    }
    Ok(if replace {
        ExistingOutlineMode::Replace
    } else if preserve {
        ExistingOutlineMode::Preserve
    } else if merge {
        ExistingOutlineMode::Merge
    } else {
        ExistingOutlineMode::Error
    })
}

fn run() -> Result<(), String> {
    let cli = parse_cli();
    configure_color(cli.color);
    match cli.command {
        Command::Inspect { input_pdf, outline } => {
            let pdf = PdfDocument::load(&input_pdf).map_err(|error| error.to_string())?;
            let labels = page_labels::labels(&pdf)?;
            let catalog = pdf.catalog().ok();
            let has_outline = catalog.and_then(|c| c.get(b"Outlines").ok()).is_some();
            let has_struct_tree = catalog
                .and_then(|c| c.get(b"StructTreeRoot").ok())
                .is_some();
            let toc_items = if pdf.is_encrypted() {
                Vec::new()
            } else {
                outlines::read(&pdf)?
            };
            let inspection = Inspection {
                pdf: input_pdf.to_string_lossy().into_owned(),
                version: pdf.version.clone(),
                page_count: pdf.get_pages().len(),
                encrypted: pdf.is_encrypted() || pdf.was_encrypted(),
                has_signature: outline_writer::has_signature(&pdf),
                has_outline,
                outline_count: toc_items.len(),
                has_struct_tree,
                page_labels: labels,
                pdfium_available: PdfiumBackend::discover().is_some(),
                outline: outline.then_some(toc_items),
            };
            json_stdout(&inspection)?;
            Ok(())
        }
        Command::Extract {
            input_pdf,
            pages,
            max_lines,
            backend,
            visual_evidence,
        } => {
            let (first, last) = resolve_page_range_for_pdf(&pages, &input_pdf)?;
            let mut lines = extract_pdf(&input_pdf, first, last, &backend, max_lines)?;
            if visual_evidence {
                add_visual_evidence(&input_pdf, &mut lines, &backend)?;
            }
            json_stdout(&lines)?;
            Ok(())
        }
        Command::Infer {
            input_pdf,
            pages,
            max_lines,
            backend,
            visual_evidence,
            format,
            apply_policy,
            policy: policy_args,
        } => {
            let started = Instant::now();
            // IR and machine-readable selections need page labels and a
            // bounded range, even for --pages all. Parse this metadata once
            // and release the PDF before starting text extraction.
            let mut source_sha256 = None;
            let ((first, last), labels) = if matches!(format, InferFormat::Ir | InferFormat::Jsonl)
                || (format == InferFormat::Json && apply_policy)
            {
                let pdf = if format == InferFormat::Ir {
                    let (pdf, digest) = load_for_review(&input_pdf)?;
                    source_sha256 = Some(digest);
                    pdf
                } else {
                    PdfDocument::load(&input_pdf)
                        .map_err(|e| format!("cannot read PDF metadata: {e}"))?
                };
                let count = page_count(&pdf)?;
                (
                    parse_page_range(&pages, Some(count))?,
                    page_labels::labels(&pdf)?,
                )
            } else {
                (
                    resolve_page_range_for_pdf(&pages, &input_pdf)?,
                    BTreeMap::new(),
                )
            };
            let mut lines = extract_pdf(&input_pdf, first, last, &backend, max_lines)?;
            if visual_evidence {
                add_visual_evidence(&input_pdf, &mut lines, &backend)?;
            }
            let candidates = if matches!(format, InferFormat::Ir) {
                infer::headings_for_ir(&lines)
            } else {
                infer::headings(&lines)
            };
            match format {
                InferFormat::Json => {
                    let output = if apply_policy {
                        let mut selected = policy_args.select(&candidates)?;
                        add_page_labels(&mut selected, &labels);
                        selected
                    } else {
                        candidates
                    };
                    json_stdout(&output)?;
                }
                InferFormat::Ir => {
                    let mut candidates = candidates;
                    add_page_labels(&mut candidates, &labels);
                    let selected = policy_args.select(&candidates)?;
                    let mut document = build_ir_document(
                        &input_pdf,
                        (first, last),
                        &lines,
                        candidates,
                        selected,
                        &policy_args,
                        started.elapsed().as_secs_f64(),
                    )?;
                    if let Some(digest) = source_sha256 {
                        document.extra.insert("source_sha256".into(), digest.into());
                    }
                    json_stdout(&document)?;
                }
                InferFormat::Tree => {
                    let selected = policy_args.select(&candidates)?;
                    println_stdout(&styled_preview(&preview::tree(&selected)))?;
                }
                InferFormat::Jsonl => {
                    let mut selected = policy_args.select(&candidates)?;
                    add_page_labels(&mut selected, &labels);
                    write_sidecar(Path::new("-"), &selected, policy_args.name(), last)?;
                }
            }
            Ok(())
        }
        Command::TocLinks {
            input_pdf,
            pages,
            max_lines,
            backend,
            format,
        } => {
            let pdf = PdfDocument::load(&input_pdf).map_err(|error| error.to_string())?;
            let page_count = page_count(&pdf)?;
            let (first, last) = parse_page_range(&pages, Some(page_count))?;
            let lines = extract_pdf(&input_pdf, first, last, &backend, max_lines)?;
            let candidates = infer::headings(&lines);
            let labels = page_labels::labels(&pdf)?;
            let mut plan = toc_links::plan_toc_links_in_range(
                &lines,
                &candidates,
                &labels,
                page_count,
                first..=last,
            );
            toc_links::annotate_existing_links(&pdf, &mut plan);
            match format {
                TocLinksFormat::Json => {
                    json_stdout(&plan)?;
                }
                TocLinksFormat::Summary => {
                    use std::fmt::Write as _;
                    let mut out = String::new();
                    let offset = |value: Option<i64>| {
                        value.map_or_else(|| "unknown".to_owned(), |n| format!("{n:+}"))
                    };
                    let pages_list: Vec<String> =
                        plan.toc_pages.iter().map(|r| r.page.to_string()).collect();
                    let _ = writeln!(
                        out,
                        "TOC pages: {}",
                        if pages_list.is_empty() {
                            "none".to_string()
                        } else {
                            pages_list.join(", ")
                        }
                    );
                    let _ = writeln!(
                        out,
                        "Parsed: {} | Resolved: {} ({} already linked, {} missing) | Unresolved: {} | Offsets: Arabic {}, Roman {}",
                        plan.parsed_count,
                        plan.resolved.len(),
                        plan.existing_links_count,
                        plan.resolved
                            .len()
                            .saturating_sub(plan.existing_links_count),
                        plan.unresolved.len(),
                        offset(plan.arabic_page_offset),
                        offset(plan.roman_page_offset)
                    );
                    for range in &plan.arabic_ranges {
                        let _ = writeln!(
                            out,
                            "  Printed {}–{} starts at PDF page {}",
                            range.printed_first, range.printed_last, range.physical_first
                        );
                    }
                    for link in &plan.resolved {
                        let status = if link.already_linked {
                            format!("{}, existing", link.resolution)
                        } else {
                            link.resolution.clone()
                        };
                        let _ = writeln!(
                            out,
                            "  p.{:<3} -> p.{:<3} [{}] {}",
                            link.source_page,
                            link.target_page,
                            status,
                            preview::single_line(&link.title)
                        );
                    }
                    for miss in &plan.unresolved {
                        let _ = writeln!(
                            out,
                            "  ? p.{:<3} ({}) {}",
                            miss.source_page,
                            miss.reason,
                            preview::single_line(&miss.title)
                        );
                    }
                    println_stdout(out.trim_end_matches('\n'))?;
                }
            }
            Ok(())
        }
        Command::Layout {
            input_pdf,
            pages,
            max_lines,
        } => {
            let (first, last) = resolve_page_range_for_pdf(&pages, &input_pdf)?;
            let library = PdfiumBackend::discover().ok_or(
                "PDFium library not found; run scripts/bootstrap_pdfium_macos.sh or set AUTOTOC_PDFIUM_LIB",
            )?;
            let backend = PdfiumBackend {
                library,
                max_lines: Some(max_lines),
            };
            let lines = backend.extract(&input_pdf, first, last)?;
            let regions = backend.analyze_regions(&input_pdf, first, last, &lines)?;
            json_stdout(&regions)?;
            Ok(())
        }
        Command::ReadingOrder {
            input_pdf,
            pages,
            max_lines,
            backend,
        } => {
            let (first, last) = resolve_page_range_for_pdf(&pages, &input_pdf)?;
            let lines = extract_pdf(&input_pdf, first, last, &backend, max_lines)?;
            let identifiers: HashMap<usize, String> = lines
                .iter()
                .enumerate()
                .map(|(index, line)| {
                    (
                        line as *const autotoc::extract::RawLine as usize,
                        format!("p{}-raw{}", line.page, index + 1),
                    )
                })
                .collect();
            let order = layout::reading_order(&lines);
            let ids = |ordered: &[&autotoc::extract::RawLine]| {
                ordered
                    .iter()
                    .map(|line| {
                        identifiers[&(*line as *const autotoc::extract::RawLine as usize)].clone()
                    })
                    .collect::<Vec<_>>()
            };
            let report = ReadingOrderReport {
                schema_version: "autotoc-reading-order-v1",
                ambiguous: order.ambiguous,
                lines: lines
                    .iter()
                    .enumerate()
                    .map(|(index, line)| ReadingLine {
                        id: format!("p{}-raw{}", line.page, index + 1),
                        page: line.page,
                        text: &line.text,
                        x0: line.x0,
                        top: line.top,
                    })
                    .collect(),
                primary: ids(&order.lines),
                alternatives: order
                    .alternate
                    .as_ref()
                    .map(|alternative| vec![ids(alternative)])
                    .unwrap_or_default(),
            };
            json_stdout(&report)?;
            Ok(())
        }
        Command::Validate { ir_json } => {
            read_ir(&ir_json)?;
            println_stdout("valid autotoc-ir-v1")
        }
        Command::Preview {
            input,
            pages,
            max_lines,
            backend,
            visual_evidence,
            policy: policy_args,
        } => {
            let is_pdf = input
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"));
            if is_pdf {
                let pdf_pages = pdf_page_count(&input)?;
                let (first, last) = parse_page_range(&pages, Some(pdf_pages))?;
                let mut lines = extract_pdf(&input, first, last, &backend, max_lines)?;
                if visual_evidence {
                    add_visual_evidence(&input, &mut lines, &backend)?;
                }
                let detected = infer::headings(&lines);
                let selected = policy_args.select(&detected)?;
                println_stdout(&styled_preview(&preview::tree(&selected)))?;
            } else {
                let document = read_ir(&input)?;
                let (_, selected) = policy_args.select_ir(&document)?;
                println_stdout(&styled_preview(&preview::tree(&selected)))?;
            }
            Ok(())
        }
        Command::Policy {
            ir_json,
            policy: policy_args,
        } => {
            let document = read_ir(&ir_json)?;
            let selected = policy_args.select(&document.raw_candidates)?;
            json_stdout(&selected)?;
            Ok(())
        }
        Command::Sidecar {
            ir_json,
            output,
            policy: policy_args,
        } => {
            if output != Path::new("-") && output == ir_json {
                return Err("output must differ from input".into());
            }
            let document = read_ir(&ir_json)?;
            let (name, selected) = policy_args.select_ir(&document)?;
            write_sidecar(&output, &selected, name, document.pages[1])?;
            if output != Path::new("-") {
                println_stdout(&format!(
                    "{} {}",
                    paint("saved", "32;1", false),
                    output.display()
                ))?;
            }
            Ok(())
        }
        Command::GenerateFromIr {
            ir_json,
            input_pdf,
            output,
            policy: policy_args,
            replace_existing,
            preserve_existing,
            merge_existing,
        } => {
            let document = read_ir(&ir_json)?;
            let pdf = reviewed_source(&document, &input_pdf)?;
            let (_, selected) = policy_args.select_ir(&document)?;
            if document.pages[1] as usize > pdf.get_pages().len() {
                return Err("IR page range extends beyond the source PDF".into());
            }
            if selected.is_empty() && !preserve_existing {
                return Err("no headings selected from IR".into());
            }
            outline_writer::inject_with_toc_links(
                &input_pdf,
                &output,
                &selected,
                existing_mode(replace_existing, preserve_existing, merge_existing)?,
                Some(pdf),
                None,
            )?;
            println_stdout(&format!(
                "{} {}",
                paint("saved", "32;1", false),
                output.display()
            ))?;
            Ok(())
        }
        Command::Generate {
            input_pdf,
            output,
            pages,
            policy: policy_args,
            replace_existing,
            preserve_existing,
            merge_existing,
            toc_links: add_toc_links,
            toc_link_mode,
            toc_link_style,
            dry_run,
            json: json_output,
            sidecar: sidecar_path,
            ocr: ocr_name,
            run_ocr,
            ocr_timeout,
            ocr_max_temp_mib,
            ocr_jobs,
            max_lines,
            backend,
            visual_evidence,
        } => {
            policy_args.resolve()?;
            let link_mode = TocLinkMode::parse(&toc_link_mode)?;
            let link_style = TocLinkStyle::parse(&toc_link_style)?;
            let outline_mode = existing_mode(replace_existing, preserve_existing, merge_existing)?;
            let output = output.unwrap_or_else(|| default_output(&input_pdf));
            if input_pdf == output {
                return Err("output must differ from input PDF".into());
            }
            if output.symlink_metadata().is_ok() {
                return Err(format!("refusing to overwrite {}", output.display()));
            }
            if let Some(sidecar) = &sidecar_path
                && sidecar != Path::new("-")
            {
                if sidecar == &input_pdf || sidecar == &output {
                    return Err("sidecar output must differ from input and output PDF".into());
                }
                if sidecar.symlink_metadata().is_ok() {
                    return Err(format!("refusing to overwrite {}", sidecar.display()));
                }
            }
            if sidecar_path.as_deref() == Some(Path::new("-")) && json_output {
                return Err("cannot combine --json with --sidecar - (both write to stdout)".into());
            }
            let pdf = PdfDocument::load(&input_pdf).map_err(|error| error.to_string())?;
            let has_outline = pdf
                .catalog()
                .ok()
                .and_then(|catalog| catalog.get(b"Outlines").ok())
                .is_some();
            if has_outline && outline_mode == ExistingOutlineMode::Error {
                return Err(
                    "input already has bookmarks; choose --preserve-existing, --merge-existing, or --replace-existing"
                        .into(),
                );
            }
            let preserve = has_outline && outline_mode == ExistingOutlineMode::Preserve;
            if !preserve || add_toc_links {
                outline_writer::rewrite_allowed(&pdf)?;
            }
            let page_count = page_count(&pdf)?;
            let (first, last) = match pages {
                Some(value) => parse_page_range(&value, Some(page_count))?,
                None => (1, page_count),
            };
            let ocr_mode = ocr::Mode::parse(&ocr_name)?;
            if run_ocr && ocr_mode == ocr::Mode::Never {
                return Err("--run-ocr requires --ocr auto or --ocr force".into());
            }
            let initial_lines = if ocr_mode == ocr::Mode::Force {
                Vec::new()
            } else {
                extract_pdf(&input_pdf, first, last, &backend, max_lines)?
            };
            let ocr_pages = ocr::target_pages(&pdf, ocr_mode, first, last, &initial_lines)?;
            let evidence = if !ocr_pages.is_empty() {
                let options = ocr::RunOptions {
                    pages: &ocr_pages,
                    mode: ocr_mode,
                    timeout: std::time::Duration::from_secs(ocr_timeout),
                    max_output_bytes: ocr_max_temp_mib.saturating_mul(1024 * 1024),
                    jobs: ocr_jobs,
                };
                options.validate()?;
                if !run_ocr || dry_run {
                    let preview = ocr::command_preview(
                        &input_pdf,
                        Path::new("<temporary>/evidence.pdf"),
                        &ocr_pages,
                        ocr_mode,
                        ocr_jobs,
                    );
                    if dry_run {
                        return if json_output {
                            let plan = serde_json::json!({
                                "schema_version":"autotoc-generate-v1","input_pdf":input_pdf,
                                "output_pdf":output,"dry_run":true,"pages":[first,last],"policy":policy_args.name(),
                                "bookmarks_planned":null,"bookmarks_written":0,"outline_preserved":preserve,
                                "ocr_plan":{"executed":false,"command_preview":preview, "estimated_page_count":ocr_pages.len(),"target_pages":ocr_pages}
                            });
                            json_stdout(&plan)
                        } else {
                            println_stdout(&format!(
                                "dry-run requires OCR before headings can be planned. No OCR executed.\n{}",
                                preview.join(" ")
                            ))
                        };
                    }
                    return Err(format!(
                        "OCR required but not authorized; review and rerun with --run-ocr:\n{}",
                        preview.join(" ")
                    ));
                }
                Some(ocr::run(&input_pdf, options)?)
            } else {
                None
            };
            let mut lines = if let Some(intermediate) = &evidence {
                if pdf_page_count(intermediate.path())? != page_count {
                    return Err(
                        "OCR changed the source page count; cannot map evidence safely".into(),
                    );
                }
                extract_pdf(intermediate.path(), first, last, &backend, max_lines)?
            } else {
                initial_lines
            };
            if visual_evidence {
                add_visual_evidence(
                    evidence.as_ref().map_or(&input_pdf, |e| e.path()),
                    &mut lines,
                    &backend,
                )?;
            }
            drop(evidence);
            let detected = infer::headings(&lines);
            let mut selected = policy_args.select(&detected)?;
            let labels = page_labels::labels(&pdf)?;
            add_page_labels(&mut selected, &labels);
            let toc_plan = add_toc_links.then(|| {
                let mut plan = toc_links::plan_toc_links_in_range(
                    &lines,
                    &detected,
                    &labels,
                    page_count,
                    first..=last,
                );
                toc_links::annotate_existing_links(&pdf, &mut plan);
                plan
            });

            if has_outline && outline_mode == ExistingOutlineMode::Replace && selected.is_empty() {
                return Err(
                    "--replace-existing cannot replace existing bookmarks with 0 selected headings (use --preserve-existing to keep existing bookmarks while adding TOC links)"
                        .into(),
                );
            }

            let has_resolved_toc_links = toc_plan
                .as_ref()
                .is_some_and(|plan| !plan.resolved.is_empty());
            if selected.is_empty() && !has_resolved_toc_links && !preserve {
                if lines.is_empty() && ocr_mode == ocr::Mode::Never {
                    return Err("no text extracted in this range. For scans, preview a short range with --ocr auto --dry-run".into());
                }
                return Err(
                    "no headings selected and no TOC links resolved; refusing to write an unchanged PDF"
                        .into(),
                );
            }

            let toc_plan_summary = toc_plan.as_ref().map(|plan| TocLinkPlanSummary {
                toc_pages: plan.toc_pages.iter().map(|r| r.page).collect(),
                arabic_page_offset: plan.arabic_page_offset,
                arabic_ranges: plan.arabic_ranges.clone(),
                roman_page_offset: plan.roman_page_offset,
                parsed_count: plan.parsed_count,
                resolved_count: plan.resolved.len(),
                existing_links_count: plan.existing_links_count,
                unresolved_count: plan.unresolved.len(),
            });

            let (planned, write_report) = if dry_run {
                let planned = if preserve {
                    0
                } else {
                    outlines::Plan::new(&pdf, &selected, has_outline && merge_existing)?.additions
                };
                (
                    planned,
                    outline_writer::WriteReport {
                        outline_preserved: has_outline && planned == 0,
                        ..Default::default()
                    },
                )
            } else {
                let staged_sidecar = sidecar_path
                    .as_deref()
                    .filter(|p| *p != Path::new("-"))
                    .map(|p| stage_sidecar(p, &selected, policy_args.name(), last))
                    .transpose()?;
                let write_report = outline_writer::inject_with_toc_links(
                    &input_pdf,
                    &output,
                    &selected,
                    outline_mode,
                    Some(pdf),
                    toc_plan.as_ref().map(|plan| (plan, link_mode, link_style)),
                )?;

                if let Some(path) = &sidecar_path {
                    if let Some(staged) = staged_sidecar {
                        staged.publish().map_err(|e| {
                            format!("PDF saved to {}, sidecar failed: {e}", output.display())
                        })?;
                    } else {
                        write_sidecar(path, &selected, policy_args.name(), last)?;
                    }
                    if !json_output && path != Path::new("-") {
                        println_stdout(&format!(
                            "{} {}",
                            paint("saved", "32;1", false),
                            path.display()
                        ))?;
                    }
                }

                (write_report.bookmarks_written, write_report)
            };
            if json_output {
                let summary = GenerateSummary {
                    schema_version: "autotoc-generate-v1",
                    input_pdf: input_pdf.to_string_lossy().into_owned(),
                    output_pdf: output.to_string_lossy().into_owned(),
                    dry_run,
                    pages: [first, last],
                    policy: policy_args.name().to_owned(),
                    bookmarks_planned: planned,
                    selected_count: selected.len(),
                    low_confidence_count: selected
                        .iter()
                        .filter(|c| c.confidence_tier == "low")
                        .count(),
                    ambiguous_level_count: selected
                        .iter()
                        .filter(|c| c.has_uncertain_level())
                        .count(),
                    page_only_count: selected.iter().filter(|c| c.is_page_only()).count(),
                    bookmarks_written: write_report.bookmarks_written,
                    ocr_pages,
                    outline_preserved: write_report.outline_preserved,
                    sidecar: sidecar_path
                        .as_ref()
                        .map(|p| p.to_string_lossy().into_owned()),
                    toc_links: write_report.toc_links,
                    toc_link_plan: toc_plan_summary,
                };
                json_stdout(&summary)?;
            } else if dry_run {
                if !preserve && !selected.is_empty() {
                    println_stdout(&styled_preview(&preview::tree(&selected)))?;
                }
                if let Some(summary) = &toc_plan_summary {
                    println_stdout(&format!(
                        "{} TOC links planned: {} resolved ({} already linked), {} unresolved across pages {:?}",
                        paint("dry-run:", "36;1", false),
                        summary.resolved_count,
                        summary.existing_links_count,
                        summary.unresolved_count,
                        summary.toc_pages
                    ))?;
                }
                println_stdout(&format!(
                    "{} would write {} ({})",
                    paint("dry-run:", "36;1", false),
                    output.display(),
                    outline_summary(planned, has_outline, outline_mode)
                ))?;
            } else if sidecar_path.as_deref() != Some(Path::new("-")) {
                if !preserve && !selected.is_empty() {
                    println_stdout(&styled_preview(&preview::tree(&selected)))?;
                }
                if let Some(link_report) = &write_report.toc_links {
                    println_stdout(&format!(
                        "{} {} TOC links ({} annotations; {} skipped existing, {} unresolved)",
                        paint("linked", "36;1", false),
                        link_report.links_added,
                        link_report.annotations_written,
                        link_report.skipped_existing,
                        link_report.unresolved_count,
                    ))?;
                }
                println_stdout(&format!(
                    "{} {} ({})",
                    paint("saved", "32;1", false),
                    output.display(),
                    outline_summary(planned, has_outline, outline_mode)
                ))?;
            }
            Ok(())
        }
    }
}

fn outline_summary(count: usize, had_outline: bool, mode: ExistingOutlineMode) -> String {
    let unit = if count == 1 { "bookmark" } else { "bookmarks" };
    match (had_outline, mode) {
        (true, ExistingOutlineMode::Preserve) => "existing bookmarks preserved".into(),
        (true, ExistingOutlineMode::Merge) => format!("{count} new {unit} merged"),
        (true, ExistingOutlineMode::Replace) => format!("{count} replacement {unit}"),
        _ => format!("{count} {unit}"),
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{} {error}", paint("error:", "31;1", true));
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flexible_page_ranges() {
        assert_eq!(parse_page_range("1-10", None).unwrap(), (1, 10));
        assert_eq!(parse_page_range("1-10", Some(3)).unwrap(), (1, 3));
        assert_eq!(parse_page_range("5", None).unwrap(), (5, 5));
        assert_eq!(parse_page_range("all", Some(42)).unwrap(), (1, 42));
        assert_eq!(parse_page_range("10-", Some(42)).unwrap(), (10, 42));
        assert!(parse_page_range("0-5", None).is_err());
        assert!(parse_page_range("10-5", None).is_err());
        assert!(parse_page_range("10-12", Some(3)).is_err());
        assert!(parse_page_range("5", Some(3)).is_err());
    }
}
