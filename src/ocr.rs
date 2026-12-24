use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Never,
    Auto,
    Force,
}

impl Mode {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "never" => Ok(Self::Never),
            "auto" => Ok(Self::Auto),
            "force" => Ok(Self::Force),
            other => Err(format!("unknown OCR mode: {other}")),
        }
    }
}

// Mixed documents often contain blank dividers, so only recommend a
// textless page in a mixed range when its resources include an image.
fn has_image(pdf: &lopdf::Document, page: lopdf::ObjectId) -> bool {
    let Ok((direct, inherited)) = pdf.get_page_resources(page) else {
        return false;
    };
    direct
        .into_iter()
        .chain(
            inherited
                .iter()
                .filter_map(|&id| pdf.get_dictionary(id).ok()),
        )
        .filter_map(|resources| resources.get_deref(b"XObject", pdf).ok()?.as_dict().ok())
        .any(|objects| {
            objects.iter().any(|(_, obj)| {
                pdf.dereference(obj)
                    .and_then(|(_, obj)| obj.as_stream())
                    .and_then(|stream| stream.dict.get(b"Subtype"))
                    .and_then(lopdf::Object::as_name)
                    .is_ok_and(|name| name == b"Image")
            })
        })
}

/// Stop as soon as the request exceeds the cap, before allocating a
/// vector proportional to a very long (or invalid) page range.
pub fn target_pages(
    pdf: &lopdf::Document,
    mode: Mode,
    first: u32,
    last: u32,
    lines: &[crate::extract::RawLine],
) -> Result<Vec<u32>, String> {
    if mode == Mode::Never {
        return Ok(Vec::new());
    }
    let text_pages: std::collections::HashSet<_> = lines.iter().map(|line| line.page).collect();
    let mixed = mode == Mode::Auto && !text_pages.is_empty();
    let pages = mixed.then(|| pdf.get_pages());
    let mut targets = Vec::new();
    for page in first..=last {
        if let Some(pages) = &pages
            && (text_pages.contains(&page)
                || !pages.get(&page).is_some_and(|&id| has_image(pdf, id)))
        {
            continue;
        }
        targets.push(page);
        if targets.len() > 50 {
            return Err(LIMIT.into());
        }
    }
    Ok(targets)
}

const LIMIT: &str = "OCR is limited to 50 pages per run; use --pages for a bounded range";

fn page_spec(pages: &[u32]) -> String {
    pages
        .chunk_by(|a, b| a.checked_add(1) == Some(*b))
        .map(|run| {
            if run.len() == 1 {
                run[0].to_string()
            } else {
                format!("{}-{}", run[0], run[run.len() - 1])
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

pub fn command_preview(
    input: &Path,
    output: &Path,
    pages: &[u32],
    mode: Mode,
    jobs: u8,
) -> Vec<String> {
    let operation = if mode == Mode::Force {
        "--force-ocr"
    } else {
        "--skip-text"
    };
    vec![
        "ocrmypdf".into(),
        operation.into(),
        "--pages".into(),
        page_spec(pages),
        "--output-type".into(),
        "pdf".into(),
        "--jobs".into(),
        jobs.to_string(),
        input.display().to_string(),
        output.display().to_string(),
    ]
}

#[derive(Clone, Copy, Debug)]
pub struct RunOptions<'a> {
    pub pages: &'a [u32],
    pub mode: Mode,
    pub timeout: Duration,
    pub max_output_bytes: u64,
    pub jobs: u8,
}

impl RunOptions<'_> {
    pub fn validate(&self) -> Result<(), String> {
        if self.mode == Mode::Never {
            return Err("OCR execution requires --ocr auto or --ocr force".into());
        }
        if self.pages.len() > 50 {
            return Err(LIMIT.into());
        }
        if self.pages.first().is_none_or(|&p| p == 0) || self.pages.windows(2).any(|w| w[1] <= w[0])
        {
            return Err("OCR needs a nonempty ascending list of one-based page numbers".into());
        }
        if !(1..=8).contains(&self.jobs) {
            return Err("OCR jobs must be between 1 and 8".into());
        }
        if self.timeout.is_zero() || self.max_output_bytes == 0 {
            return Err("OCR timeout and size limit must be positive".into());
        }
        Ok(())
    }
}

/// Only clean up paths inside a private directory created by this run.
/// Retain the intermediate just long enough for extraction and visual evidence.
pub struct Intermediate {
    directory: PathBuf,
    pdf: PathBuf,
}

impl Intermediate {
    pub fn path(&self) -> &Path {
        &self.pdf
    }
    fn create() -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        loop {
            let directory = std::env::temp_dir().join(format!(
                "autotoc-ocr-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match builder.create(&directory) {
                Ok(()) => {
                    return Ok(Self {
                        pdf: directory.join("evidence.pdf"),
                        directory,
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("cannot create OCR workspace: {e}")),
            }
        }
    }
}

impl Drop for Intermediate {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.pdf);
        let _ = fs::remove_dir(&self.directory);
    }
}

pub fn run(input: &Path, options: RunOptions<'_>) -> Result<Intermediate, String> {
    options.validate()?;
    let intermediate = Intermediate::create()?;
    let output = intermediate.path();
    let args = command_preview(input, output, options.pages, options.mode, options.jobs);
    let mut child = Command::new(&args[0])
        .args(&args[1..args.len() - 2])
        .arg(
            input
                .canonicalize()
                .map_err(|e| format!("cannot read OCR input: {e}"))?,
        )
        .arg(output)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|error| format!("cannot launch OCRmyPDF: {error}"))?;
    let started = Instant::now();
    loop {
        let status = child.try_wait().map_err(|error| error.to_string())?;
        let metadata = output.symlink_metadata().ok();
        // Check the final file even when the process exited between polls.
        if metadata
            .as_ref()
            .is_some_and(|m| !m.is_file() || m.len() > options.max_output_bytes)
        {
            if status.is_none() {
                let _ = child.kill();
                let _ = child.wait();
            }
            return Err(format!(
                "invalid OCR intermediate or output exceeded {} MiB",
                options.max_output_bytes / (1024 * 1024)
            ));
        }
        if let Some(status) = status {
            if !status.success() {
                return Err(format!("OCRmyPDF exited with {status}"));
            }
            if metadata.is_none_or(|m| m.len() == 0) {
                return Err("OCRmyPDF produced no output".into());
            }
            return Ok(intermediate);
        }
        if started.elapsed() >= options.timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "OCRmyPDF exceeded {} seconds",
                options.timeout.as_secs()
            ));
        }
        thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workspace_owns_only_its_private_intermediate() {
        let first = Intermediate::create().unwrap();
        let second = Intermediate::create().unwrap();
        let path = first.path().to_path_buf();
        assert_ne!(path, second.path());
        fs::write(&path, b"partial").unwrap();
        drop(first);
        assert!(!path.parent().unwrap().exists());
        assert!(second.directory.exists());
    }

    #[test]
    fn rejects_unbounded_runs_before_launching() {
        let options = RunOptions {
            pages: &[1, 50],
            mode: Mode::Force,
            timeout: Duration::from_secs(1),
            max_output_bytes: 100,
            jobs: 1,
        };
        options.validate().unwrap();
        for bad in [
            RunOptions {
                pages: &[1; 51],
                ..options
            },
            RunOptions {
                pages: &[0],
                ..options
            },
            RunOptions {
                pages: &[3, 2],
                ..options
            },
            RunOptions { jobs: 0, ..options },
            RunOptions {
                timeout: Duration::ZERO,
                ..options
            },
            RunOptions {
                max_output_bytes: 0,
                ..options
            },
            RunOptions {
                mode: Mode::Never,
                ..options
            },
        ] {
            assert!(bad.validate().is_err());
        }
    }
    #[test]
    fn preview_is_bounded_and_non_destructive() {
        let args = command_preview(
            Path::new("in.pdf"),
            Path::new("out.pdf"),
            &[2, 3, 4, 7, 9, 10],
            Mode::Auto,
            1,
        );
        assert!(args.contains(&"2-4,7,9-10".to_string()));
        assert_eq!(args.last().map(String::as_str), Some("out.pdf"));
    }
}
