use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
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

pub fn command_preview(
    input: &Path,
    output: &Path,
    first: u32,
    last: u32,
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
        format!("{first}-{last}"),
        "--output-type".into(),
        "pdf".into(),
        "--jobs".into(),
        jobs.to_string(),
        input.display().to_string(),
        output.display().to_string(),
    ]
}

#[derive(Clone, Copy, Debug)]
pub struct RunOptions {
    pub first: u32,
    pub last: u32,
    pub mode: Mode,
    pub timeout: Duration,
    pub max_output_bytes: u64,
    pub jobs: u8,
}

pub fn run(input: &Path, output: &Path, options: RunOptions) -> Result<PathBuf, String> {
    if options.mode == Mode::Never {
        return Err("OCR execution requested with --ocr never".into());
    }
    if output.exists() {
        return Err(format!(
            "refusing to overwrite OCR intermediate {}",
            output.display()
        ));
    }
    if !(1..=8).contains(&options.jobs) {
        return Err("OCR jobs must be between 1 and 8".into());
    }
    let args = command_preview(
        input,
        output,
        options.first,
        options.last,
        options.mode,
        options.jobs,
    );
    let mut child = Command::new(&args[0])
        .args(&args[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|error| format!("cannot launch OCRmyPDF: {error}"))?;
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            return if status.success() {
                Ok(output.to_path_buf())
            } else {
                Err(format!("OCRmyPDF exited with {status}"))
            };
        }
        if started.elapsed() >= options.timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "OCRmyPDF exceeded {} seconds",
                options.timeout.as_secs()
            ));
        }
        if output
            .metadata()
            .ok()
            .is_some_and(|metadata| metadata.len() > options.max_output_bytes)
        {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(output);
            return Err(format!(
                "OCR intermediate exceeded {} MiB",
                options.max_output_bytes / (1024 * 1024)
            ));
        }
        thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_is_bounded_and_non_destructive() {
        let args = command_preview(
            Path::new("in.pdf"),
            Path::new("out.pdf"),
            2,
            4,
            Mode::Auto,
            1,
        );
        assert!(args.contains(&"2-4".to_string()));
        assert_eq!(args.last().map(String::as_str), Some("out.pdf"));
    }
}
