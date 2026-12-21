//! `tolmachukd run --log-file PATH`: the log in a file, rotated by size (the
//! current file, and one `.1` before it), so nothing is lost when the app
//! that started the daemon shows no stderr. What was said is never logged
//! above debug level (subtitles go to stdout only).

use parking_lot::Mutex;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const MAX_BYTES: u64 = 5_000_000;

#[derive(Clone)]
pub struct LogFile(Arc<Mutex<Inner>>);

struct Inner {
    path: PathBuf,
    /// None only while rotating.
    file: Option<File>,
    len: u64,
    max: u64,
}

impl LogFile {
    pub fn open(path: &Path, max: u64) -> std::io::Result<Self> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        let len = file.metadata()?.len();
        Ok(LogFile(Arc::new(Mutex::new(Inner { path: path.to_path_buf(), file: Some(file), len, max }))))
    }
}

impl Inner {
    fn rotate(&mut self) -> std::io::Result<()> {
        let old = PathBuf::from(format!("{}.1", self.path.display()));
        let _ = std::fs::remove_file(&old);
        // Windows cannot rename an open file
        drop(self.file.take());
        let renamed = std::fs::rename(&self.path, &old);
        self.file = Some(OpenOptions::new().create(true).append(true).open(&self.path)?);
        self.len = if renamed.is_ok() { 0 } else { self.file.as_ref().map_or(0, |f| f.metadata().map_or(0, |m| m.len())) };
        renamed
    }
}

impl Write for LogFile {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut g = self.0.lock();
        if g.len > 0 && g.len + buf.len() as u64 > g.max {
            // keep logging even if the rename fails (e.g. the file is open elsewhere)
            if g.rotate().is_err() {
                g.len = 0;
            }
        }
        match g.file.as_mut() {
            Some(f) => f.write_all(buf)?,
            None => return Err(std::io::Error::other("log file not open")),
        }
        g.len += buf.len() as u64;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self.0.lock().file.as_mut() {
            Some(f) => f.flush(),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_by_size() {
        let dir = std::env::temp_dir().join(format!("tolmachuk-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("tolmachukd.log");
        let mut log = LogFile::open(&path, 100).unwrap();
        for i in 0..30 {
            writeln!(log, "line {i:02}").unwrap();
        }
        let now = std::fs::read_to_string(&path).unwrap();
        let old = std::fs::read_to_string(dir.join("tolmachukd.log.1")).unwrap();
        assert!(now.len() <= 100 && old.len() <= 100, "{} {}", now.len(), old.len());
        assert!(now.ends_with("line 29\n"), "{now}");
        assert!(old.contains("line 2"), "{old}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
