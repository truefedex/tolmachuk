//! Hashing files and folders, and unpacking archives safely.

use anyhow::{bail, Context};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Component, Path, PathBuf};
use tolmachuk_core::models::{Contents, PACKAGE_MARKER};

/// Size and SHA-256 (lower-case hex) of some bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hashed {
    pub size: u64,
    pub sha256: String,
}

/// Feeds bytes to SHA-256 and counts them.
#[derive(Default)]
pub struct Hasher {
    sha: Sha256,
    size: u64,
}

impl Hasher {
    pub fn update(&mut self, bytes: &[u8]) {
        self.sha.update(bytes);
        self.size += bytes.len() as u64;
    }
    pub fn finish(self) -> Hashed {
        Hashed { size: self.size, sha256: hex::encode(self.sha.finalize()) }
    }
}

pub fn hash_bytes(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub fn hash_file(path: &Path) -> anyhow::Result<Hashed> {
    let mut f = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut h = Hasher::default();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).with_context(|| format!("reading {}", path.display()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finish())
}

/// The [`Contents`] of an installed package's folder: every file below it
/// except the package marker. Links are refused: an installed package has
/// none.
pub fn contents_of(dir: &Path) -> anyhow::Result<Contents> {
    let mut entries = Vec::new();
    let mut size = 0;
    walk(dir, "", &mut |rel, path| {
        let h = hash_file(path)?;
        size += h.size;
        entries.push((rel.to_string(), h.sha256));
        Ok(())
    })?;
    let listing = Contents::listing(&entries);
    Ok(Contents { files: entries.len() as u64, size, sha256: hash_bytes(listing.as_bytes()) })
}

fn walk(dir: &Path, prefix: &str, f: &mut dyn FnMut(&str, &Path) -> anyhow::Result<()>) -> anyhow::Result<()> {
    let mut items: Vec<_> = std::fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .collect::<Result<_, _>>()?;
    items.sort_by_key(|e| e.file_name());
    for e in items {
        let name = e.file_name().into_string().map_err(|n| anyhow::anyhow!("file name {n:?} is not UTF-8"))?;
        if prefix.is_empty() && name == PACKAGE_MARKER {
            continue;
        }
        let rel = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
        let path = e.path();
        let meta = std::fs::symlink_metadata(&path)?;
        if meta.is_dir() {
            walk(&path, &rel, f)?;
        } else if meta.is_file() {
            f(&rel, &path)?;
        } else {
            bail!("{} is a link or a special file", path.display());
        }
    }
    Ok(())
}

/// Unpacks a `.tar.bz2` into `into` (created if missing). Fails, leaving a
/// partly unpacked folder for the caller to delete, on any entry that would
/// land outside `into` (an absolute path, `..`) and on links and special
/// files. Returns the top-level names it created.
pub fn unpack_tar_bz2(archive: &Path, into: &Path) -> anyhow::Result<Vec<String>> {
    let file = File::open(archive).with_context(|| format!("opening {}", archive.display()))?;
    let mut tar = tar::Archive::new(bzip2::read::BzDecoder::new(BufReader::new(file)));
    std::fs::create_dir_all(into)?;
    let mut top = Vec::new();
    for entry in tar.entries().with_context(|| format!("reading {}", archive.display()))? {
        let mut entry = entry.with_context(|| format!("reading {}", archive.display()))?;
        let path = entry.path()?.into_owned();
        let rel = safe_relative(&path)
            .with_context(|| format!("{}: entry {} leaves the folder", archive.display(), path.display()))?;
        let Some(first) = rel.components().next() else { continue };
        let first = first.as_os_str().to_string_lossy().into_owned();
        use tar::EntryType as T;
        match entry.header().entry_type() {
            T::Regular | T::Continuous => {
                let dest = into.join(&rel);
                if let Some(parent) = dest.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let mut out = File::create(&dest).with_context(|| format!("creating {}", dest.display()))?;
                std::io::copy(&mut entry, &mut out).with_context(|| format!("unpacking {}", rel.display()))?;
            }
            T::Directory => std::fs::create_dir_all(into.join(&rel))?,
            T::XGlobalHeader | T::XHeader | T::GNULongName | T::GNULongLink => continue,
            other => bail!("{}: entry {} is a {other:?}, not a file or folder", archive.display(), rel.display()),
        }
        if !top.contains(&first) {
            top.push(first);
        }
    }
    Ok(top)
}

/// `path` without `.` parts, if it stays inside its folder.
fn safe_relative(path: &Path) -> anyhow::Result<PathBuf> {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Normal(p) => out.push(p),
            Component::CurDir => {}
            _ => bail!("not a plain relative path"),
        }
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A temporary folder removed when dropped.
    pub struct TempDir(pub PathBuf);
    impl TempDir {
        pub fn new(name: &str) -> Self {
            let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let p = std::env::temp_dir().join(format!("tolmachuk-models-{name}-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&p).unwrap();
            TempDir(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A tar.bz2 of (path, bytes) regular files.
    pub fn tar_bz2(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let enc = bzip2::write::BzEncoder::new(&mut out, bzip2::Compression::fast());
            let mut b = tar::Builder::new(enc);
            for (path, data) in files {
                let mut h = tar::Header::new_gnu();
                h.set_size(data.len() as u64);
                h.set_mode(0o644);
                h.set_entry_type(tar::EntryType::Regular);
                // set_path refuses "..": write the name field directly
                let name = path.as_bytes();
                h.as_old_mut().name[..name.len()].copy_from_slice(name);
                h.set_cksum();
                b.append(&h, *data).unwrap();
            }
            b.into_inner().unwrap().finish().unwrap();
        }
        out
    }

    #[test]
    fn contents_match_sha256sum_of_the_listing() {
        let t = TempDir::new("contents");
        std::fs::create_dir_all(t.0.join("d")).unwrap();
        std::fs::write(t.0.join("b.txt"), b"bee").unwrap();
        std::fs::write(t.0.join("d/a.txt"), b"ay").unwrap();
        std::fs::write(t.0.join(PACKAGE_MARKER), b"id").unwrap();
        let c = contents_of(&t.0).unwrap();
        assert_eq!((c.files, c.size), (2, 5));
        let listing = format!("{}  b.txt\n{}  d/a.txt\n", hash_bytes(b"bee"), hash_bytes(b"ay"));
        assert_eq!(c.sha256, hash_bytes(listing.as_bytes()));
        assert_eq!(hash_file(&t.0.join("b.txt")).unwrap(), Hashed { size: 3, sha256: hash_bytes(b"bee") });
    }

    #[test]
    fn unpacks_and_refuses_paths_that_leave_the_folder() {
        let t = TempDir::new("unpack");
        let good = t.0.join("good.tar.bz2");
        std::fs::write(&good, tar_bz2(&[("voice/a.onnx", b"model"), ("voice/x/y.txt", b"y")])).unwrap();
        let top = unpack_tar_bz2(&good, &t.0.join("out")).unwrap();
        assert_eq!(top, ["voice"]);
        assert_eq!(std::fs::read(t.0.join("out/voice/x/y.txt")).unwrap(), b"y");

        let bad = t.0.join("bad.tar.bz2");
        std::fs::write(&bad, tar_bz2(&[("voice/a", b"1"), ("../evil", b"2")])).unwrap();
        let e = unpack_tar_bz2(&bad, &t.0.join("out2")).unwrap_err();
        assert!(format!("{e:#}").contains("leaves the folder"), "{e:#}");
        assert!(!t.0.join("evil").exists());
    }
}
