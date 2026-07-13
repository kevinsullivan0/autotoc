use autotoc::{
    extract::{ExtractionBackend, PopplerBackend},
    infer,
    ir::Document,
    layout, ocr,
    outline_writer::{self, ExistingOutlineMode},
    page_labels,
    pdfium_extract::PdfiumBackend,
    policy, preview, sidecar, validate,
};
use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};
use lopdf::Document as PdfDocument;
use serde::Serialize;
use std::{
    collections::HashMap,
    fs,
    fs::OpenOptions,
    io::{self, IsTerminal, Write},
    path::PathBuf,
    sync::atomic::{AtomicU8, Ordering},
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
#[command(version, about, styles = CLAP_STYLES)]
struct Cli {
    /// Color terminal output; JSON and redirected output remain plain in auto mode.
    #[arg(long, global = true, value_enum, default_value = "auto")]
    color: OutputColor,
    #[command(subcommand)]
    command: Command,
}

#[derive(Args, Clone)]
struct PolicyArgs {
    #[arg(long, default_value = "publisher")]
    policy: String,
    #[arg(long)]
    max_depth: Option<u8>,
    #[arg(long)]
    include_title: bool,
    #[arg(long)]
    include_abstract: bool,
    #[arg(long)]
    include_contents: bool,
    #[arg(long)]
    exclude_references: bool,
    #[arg(long)]
    exclude_appendix_details: bool,
    #[arg(long)]
    exclude_unnumbered: bool,
}

impl PolicyArgs {
    fn resolve(&self) -> Result<(policy::Policy, policy::Options), String> {
        let selected = policy::Policy::parse(&self.policy)?;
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

    fn select(
        &self,
        candidates: &[autotoc::ir::Candidate],
    ) -> Result<Vec<autotoc::ir::Candidate>, String> {
        let (name, options) = self.resolve()?;
        Ok(policy::select_with_options(candidates, name, &options))
    }
}

#[derive(Subcommand)]
enum Command {
    /// Inspect PDF metadata, page labels, encryption, and existing outlines.
    Inspect { input_pdf: PathBuf },
    /// Extract raw visual lines and geometry as JSON.
    Extract {
        input_pdf: PathBuf,
        #[arg(long, default_value = "1-10")]
        pages: String,
        #[arg(long, default_value_t = 1_000_000)]
        max_lines: usize,
        #[arg(long, default_value = "auto")]
        backend: String,
        #[arg(long)]
        visual_evidence: bool,
    },
    /// Infer heading candidates without modifying the PDF.
    Infer {
        input_pdf: PathBuf,
        #[arg(long, default_value = "1-10")]
        pages: String,
        #[arg(long, default_value_t = 1_000_000)]
        max_lines: usize,
        #[arg(long, default_value = "auto")]
        backend: String,
        #[arg(long)]
        visual_evidence: bool,
    },
    /// Report PDFium image, figure, form, table, and sidebar regions.
    Layout {
        input_pdf: PathBuf,
        #[arg(long, default_value = "1-10")]
        pages: String,
        #[arg(long, default_value_t = 1_000_000)]
        max_lines: usize,
    },
    /// Emit primary and alternate reading-order sequences.
    ReadingOrder {
        input_pdf: PathBuf,
        #[arg(long, default_value = "1-10")]
        pages: String,
        #[arg(long, default_value_t = 1_000_000)]
        max_lines: usize,
        #[arg(long, default_value = "auto")]
        backend: String,
    },
    /// Validate an autotoc-ir-v1 JSON document.
    Validate { ir_json: PathBuf },
    /// Print a compact tree from an existing IR document.
    Preview { ir_json: PathBuf },
    /// Apply a navigation policy to an existing IR document.
    Policy {
        ir_json: PathBuf,
        #[command(flatten)]
        policy: PolicyArgs,
    },
    /// Write a JSONL navigation sidecar from existing IR.
    Sidecar {
        ir_json: PathBuf,
        #[arg(long)]
        output: PathBuf,
        #[command(flatten)]
        policy: PolicyArgs,
    },
    /// Inject bookmarks from an existing IR document.
    GenerateFromIr {
        ir_json: PathBuf,
        input_pdf: PathBuf,
        #[arg(long)]
        output: PathBuf,
        #[command(flatten)]
        policy: PolicyArgs,
        #[arg(long)]
        replace_existing: bool,
        #[arg(long)]
        preserve_existing: bool,
        #[arg(long)]
        merge_existing: bool,
    },
    /// Infer structure and write a new PDF with bookmarks.
    Generate {
        input_pdf: PathBuf,
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long)]
        pages: Option<String>,
        #[command(flatten)]
        policy: PolicyArgs,
        #[arg(long)]
        replace_existing: bool,
        #[arg(long)]
        preserve_existing: bool,
        #[arg(long)]
        merge_existing: bool,
        #[arg(long)]
        sidecar: Option<PathBuf>,
        #[arg(long, default_value = "never")]
        ocr: String,
        #[arg(long)]
        run_ocr: bool,
        #[arg(long, default_value_t = 300)]
        ocr_timeout: u64,
        #[arg(long, default_value_t = 2048)]
        ocr_max_temp_mib: u64,
        #[arg(long, default_value_t = 1)]
        ocr_jobs: u8,
        #[arg(long, default_value_t = 1_000_000)]
        max_lines: usize,
        #[arg(long, default_value = "auto")]
        backend: String,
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
    has_outline: bool,
    page_labels: std::collections::BTreeMap<u32, String>,
    pdfium_available: bool,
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

struct TemporaryPath(Option<PathBuf>);

impl Drop for TemporaryPath {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

fn read(path: &PathBuf) -> Result<Document, String> {
    let text = fs::read_to_string(path).map_err(|error| error.to_string())?;
    serde_json::from_str(&text).map_err(|error| error.to_string())
}

fn page_range(value: &str) -> Result<(u32, u32), String> {
    let (first, last) = value.split_once('-').ok_or("pages must look like 1-10")?;
    Ok((
        first.parse::<u32>().map_err(|error| error.to_string())?,
        last.parse::<u32>().map_err(|error| error.to_string())?,
    ))
}

fn extract_pdf(
    input: &std::path::Path,
    first: u32,
    last: u32,
    backend: &str,
    max_lines: usize,
) -> Result<Vec<autotoc::extract::RawLine>, String> {
    let poppler = || {
        PopplerBackend {
            max_lines: Some(max_lines),
        }
        .extract(input, first, last)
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
    input: &std::path::Path,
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

fn default_output(input: &std::path::Path) -> PathBuf {
    let stem = input
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("document");
    input.with_file_name(format!("{stem}_tagged.pdf"))
}

fn write_sidecar(
    output: &PathBuf,
    candidates: &[autotoc::ir::Candidate],
    policy_name: &str,
) -> Result<(), String> {
    let records = sidecar::records(candidates, policy_name);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output)
        .map_err(|error| format!("refusing to overwrite {}: {error}", output.display()))?;
    for record in records {
        serde_json::to_writer(&mut file, &record).map_err(|error| error.to_string())?;
        file.write_all(b"\n").map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn add_page_labels(
    candidates: &mut [autotoc::ir::Candidate],
    pdf: &PdfDocument,
) -> Result<(), String> {
    let labels = page_labels::labels(pdf)?;
    for candidate in candidates {
        if let Some(label) = labels.get(&candidate.page) {
            candidate.extra.insert(
                "page_label".into(),
                serde_json::Value::String(label.clone()),
            );
        }
    }
    Ok(())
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
        Command::Inspect { input_pdf } => {
            let pdf = PdfDocument::load(&input_pdf).map_err(|error| error.to_string())?;
            let page_labels = page_labels::labels(&pdf)?;
            let inspection = Inspection {
                pdf: input_pdf.to_string_lossy().into_owned(),
                version: pdf.version.clone(),
                page_count: pdf.get_pages().len(),
                encrypted: pdf.is_encrypted(),
                has_outline: pdf
                    .catalog()
                    .ok()
                    .and_then(|catalog| catalog.get(b"Outlines").ok())
                    .is_some(),
                page_labels,
                pdfium_available: PdfiumBackend::discover().is_some(),
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&inspection).map_err(|error| error.to_string())?
            );
            Ok(())
        }
        Command::Extract {
            input_pdf,
            pages,
            max_lines,
            backend,
            visual_evidence,
        } => {
            let (first, last) = page_range(&pages)?;
            let mut lines = extract_pdf(&input_pdf, first, last, &backend, max_lines)?;
            if visual_evidence {
                add_visual_evidence(&input_pdf, &mut lines, &backend)?;
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&lines).map_err(|error| error.to_string())?
            );
            Ok(())
        }
        Command::Infer {
            input_pdf,
            pages,
            max_lines,
            backend,
            visual_evidence,
        } => {
            let (first, last) = page_range(&pages)?;
            let mut lines = extract_pdf(&input_pdf, first, last, &backend, max_lines)?;
            if visual_evidence {
                add_visual_evidence(&input_pdf, &mut lines, &backend)?;
            }
            let candidates = infer::headings(&lines);
            println!(
                "{}",
                serde_json::to_string_pretty(&candidates).map_err(|error| error.to_string())?
            );
            Ok(())
        }
        Command::Layout {
            input_pdf,
            pages,
            max_lines,
        } => {
            let (first, last) = page_range(&pages)?;
            let library = PdfiumBackend::discover().ok_or(
                "PDFium library not found; run scripts/bootstrap_pdfium_macos.sh or set AUTOTOC_PDFIUM_LIB",
            )?;
            let backend = PdfiumBackend {
                library,
                max_lines: Some(max_lines),
            };
            let lines = backend.extract(&input_pdf, first, last)?;
            let regions = backend.analyze_regions(&input_pdf, first, last, &lines)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&regions).map_err(|error| error.to_string())?
            );
            Ok(())
        }
        Command::ReadingOrder {
            input_pdf,
            pages,
            max_lines,
            backend,
        } => {
            let (first, last) = page_range(&pages)?;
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
            println!(
                "{}",
                serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
            );
            Ok(())
        }
        Command::Validate { ir_json } => {
            let errors = validate::document(&read(&ir_json)?);
            if errors.is_empty() {
                println!("valid autotoc-ir-v1");
                Ok(())
            } else {
                Err(errors.join("\n"))
            }
        }
        Command::Preview { ir_json } => {
            let document = read(&ir_json)?;
            println!("{}", styled_preview(&preview::tree(&document.candidates)));
            Ok(())
        }
        Command::Policy {
            ir_json,
            policy: policy_args,
        } => {
            let document = read(&ir_json)?;
            let mut selected = policy_args.select(&document.raw_candidates)?;
            if let Ok(pdf) = PdfDocument::load(&document.pdf) {
                add_page_labels(&mut selected, &pdf)?;
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&selected).map_err(|error| error.to_string())?
            );
            Ok(())
        }
        Command::Sidecar {
            ir_json,
            output,
            policy: policy_args,
        } => {
            if output == ir_json {
                return Err("output must differ from input".into());
            }
            let document = read(&ir_json)?;
            let mut selected = policy_args.select(&document.raw_candidates)?;
            if let Ok(pdf) = PdfDocument::load(&document.pdf) {
                add_page_labels(&mut selected, &pdf)?;
            }
            write_sidecar(&output, &selected, &policy_args.policy)?;
            println!("{} {}", paint("saved", "32;1", false), output.display());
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
            let document = read(&ir_json)?;
            if document.pdf != input_pdf.to_string_lossy() {
                return Err("IR source PDF does not match input PDF".into());
            }
            let mut selected = policy_args.select(&document.raw_candidates)?;
            let pdf = PdfDocument::load(&input_pdf).map_err(|error| error.to_string())?;
            add_page_labels(&mut selected, &pdf)?;
            outline_writer::inject(
                &input_pdf,
                &output,
                &selected,
                existing_mode(replace_existing, preserve_existing, merge_existing)?,
            )?;
            println!("{} {}", paint("saved", "32;1", false), output.display());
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
            let output = output.unwrap_or_else(|| default_output(&input_pdf));
            let pdf = PdfDocument::load(&input_pdf).map_err(|error| error.to_string())?;
            let page_count = pdf.get_pages().len() as u32;
            let (first, last) = match pages {
                Some(value) => page_range(&value)?,
                None => (1, page_count),
            };
            let ocr_mode = ocr::Mode::parse(&ocr_name)?;
            let initial_lines = if ocr_mode == ocr::Mode::Force {
                Vec::new()
            } else {
                extract_pdf(&input_pdf, first, last, &backend, max_lines)?
            };
            let need_ocr = ocr_mode == ocr::Mode::Force
                || (ocr_mode == ocr::Mode::Auto && initial_lines.is_empty());
            if need_ocr && last - first + 1 > 50 {
                return Err(
                    "OCR is limited to 50 pages per run; use --pages to authorize a bounded range"
                        .into(),
                );
            }
            let mut temporary = TemporaryPath(None);
            let mut evidence_pdf = input_pdf.clone();
            let mut lines = if need_ocr {
                let intermediate = output.with_extension("autotoc-ocr.pdf");
                let preview = ocr::command_preview(
                    &input_pdf,
                    &intermediate,
                    first,
                    last,
                    ocr_mode,
                    ocr_jobs,
                );
                if !run_ocr {
                    return Err(format!(
                        "OCR required but not authorized; review and rerun with --run-ocr:\n{}",
                        preview.join(" ")
                    ));
                }
                let path = ocr::run(
                    &input_pdf,
                    &intermediate,
                    first,
                    last,
                    ocr_mode,
                    std::time::Duration::from_secs(ocr_timeout),
                    ocr_max_temp_mib.saturating_mul(1024 * 1024),
                    ocr_jobs,
                )?;
                temporary.0 = Some(path.clone());
                evidence_pdf = path.clone();
                extract_pdf(&path, first, last, &backend, max_lines)?
            } else {
                initial_lines
            };
            if visual_evidence {
                add_visual_evidence(&evidence_pdf, &mut lines, &backend)?;
            }
            let detected = infer::headings(&lines);
            let mut selected = policy_args.select(&detected)?;
            add_page_labels(&mut selected, &pdf)?;
            if selected.is_empty() {
                return Err("no headings selected; refusing to create an empty outline".into());
            }
            println!("{}", styled_preview(&preview::tree(&selected)));
            outline_writer::inject(
                &input_pdf,
                &output,
                &selected,
                existing_mode(replace_existing, preserve_existing, merge_existing)?,
            )?;
            if let Some(path) = sidecar_path {
                write_sidecar(&path, &selected, &policy_args.policy)?;
                println!("{} {}", paint("saved", "32;1", false), path.display());
            }
            println!("{} {}", paint("saved", "32;1", false), output.display());
            Ok(())
        }
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{} {error}", paint("error:", "31;1", true));
        std::process::exit(1);
    }
}
