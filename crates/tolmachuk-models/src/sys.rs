//! What the installer needs from the operating system: free disk space, and a
//! lock that one download at a time holds. The lock is the OS's, so it goes
//! away with the process when the GUI kills a download to cancel it.

use anyhow::Context;
use std::fs::File;
use std::path::{Path, PathBuf};

/// Bytes free for this user on the volume of `path` (or of its nearest
/// existing parent).
pub fn free_space(path: &Path) -> anyhow::Result<u64> {
    let mut p = path.to_path_buf();
    while !p.exists() {
        if !p.pop() {
            break;
        }
    }
    imp::free_space(&p).with_context(|| format!("free space on {}", p.display()))
}

/// Held while packages are installed, verified or removed in a models folder.
pub struct DirLock {
    _file: File,
    path: PathBuf,
}

impl DirLock {
    pub const FILE: &'static str = ".tolmachuk-lock";

    /// Takes the lock of `dir` (created if missing), or fails at once if
    /// another process holds it.
    pub fn acquire(dir: &Path) -> anyhow::Result<DirLock> {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let path = dir.join(Self::FILE);
        let file = imp::lock(&path).with_context(|| {
            format!("another Tolmachuk download or model change is running in {} (lock {})", dir.display(), path.display())
        })?;
        Ok(DirLock { _file: file, path })
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(unix)]
mod imp {
    use std::fs::{File, OpenOptions};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::io::AsRawFd;
    use std::path::Path;

    pub fn free_space(p: &Path) -> std::io::Result<u64> {
        let c = std::ffi::CString::new(p.as_os_str().as_bytes())?;
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: a valid C string and a zeroed struct for the result.
        if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        #[allow(clippy::unnecessary_cast)]
        Ok(st.f_bavail as u64 * st.f_frsize as u64)
    }

    pub fn lock(path: &Path) -> std::io::Result<File> {
        let f = OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
        // SAFETY: a valid open descriptor.
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(f)
    }
}

#[cfg(windows)]
mod imp {
    use std::fs::{File, OpenOptions};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::Path;

    pub fn free_space(p: &Path) -> std::io::Result<u64> {
        let wide: Vec<u16> = p.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut free = 0u64;
        // SAFETY: a NUL-terminated wide string and valid out pointers.
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(free)
    }

    /// Opened with no sharing: no other process can open it while we hold it.
    pub fn lock(path: &Path) -> std::io::Result<File> {
        OpenOptions::new().create(true).truncate(false).write(true).share_mode(0).open(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::TempDir;

    #[test]
    fn one_lock_at_a_time() {
        let t = TempDir::new("lock");
        let a = DirLock::acquire(&t.0).unwrap();
        // on Unix flock is per open file, so a second open in this process conflicts too
        assert!(DirLock::acquire(&t.0).is_err());
        drop(a);
        DirLock::acquire(&t.0).unwrap();
        assert!(free_space(&t.0.join("not/yet")).unwrap() > 0);
    }
}
