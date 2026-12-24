//! Stage a complete file in its destination directory, then publish it
//! without replacing an existing path, including a dangling symlink.
use std::{
    fs::{self, File, OpenOptions},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);

pub struct Pending {
    path: PathBuf,
    target: PathBuf,
}

impl Pending {
    pub fn stage(
        target: &Path,
        write: impl FnOnce(&mut BufWriter<File>) -> Result<(), String>,
    ) -> Result<Self, String> {
        if target.symlink_metadata().is_ok() {
            return Err(format!("refusing to overwrite {}", target.display()));
        }
        let (path, file) = loop {
            let path = target.with_file_name(format!(
                ".autotoc-{}-{}.tmp",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&path) {
                Ok(file) => break (path, file),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(format!(
                        "cannot create output for {}: {e}",
                        target.display()
                    ));
                }
            }
        };
        let pending = Self {
            path,
            target: target.to_owned(),
        };
        let mut buffer = BufWriter::new(file);
        write(&mut buffer)?;
        buffer
            .flush()
            .and_then(|()| buffer.get_ref().sync_all())
            .map_err(|e| format!("cannot finish {}: {e}", target.display()))?;
        Ok(pending)
    }
    pub fn publish(self) -> Result<(), String> {
        fs::hard_link(&self.path, &self.target).map_err(|e| {
            format!(
                "cannot create {} without overwriting: {e}",
                self.target.display()
            )
        })
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_and_competing_writes_do_not_publish_partial_bytes() {
        let path = std::env::temp_dir().join(format!(
            "autotoc-test-{}-{}.json",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        assert!(
            Pending::stage(&path, |w| {
                w.write_all(b"part").unwrap();
                Err("write failed".into())
            })
            .is_err()
        );
        assert!(!path.exists());
        let staged =
            Pending::stage(&path, |w| w.write_all(b"new").map_err(|e| e.to_string())).unwrap();
        File::create_new(&path)
            .unwrap()
            .write_all(b"other")
            .unwrap();
        assert!(staged.publish().is_err());
        assert_eq!(fs::read(&path).unwrap(), b"other");
        fs::remove_file(path).unwrap();
    }
}
