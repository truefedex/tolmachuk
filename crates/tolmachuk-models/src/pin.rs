//! `tolmachukd models pin`: fills in a catalogue's sizes, SHA-256 and archive
//! contents, editing the TOML text in place so that its comments stay.
//!
//! Where the bytes come from, for each file:
//! - a local copy, if one of `local` (models folders) has it: the archive by
//!   its file name, a plain file as `<install_dir>/<name>` or `<name>`;
//! - else, for a plain Hugging Face file, the size and SHA-256 its server
//!   reports (`X-Linked-Size`, `X-Linked-ETag`), unless `download` is set;
//! - else a download into `work_dir`, deleted afterwards.
//!
//! A SHA-256 already in the catalogue must match what is found, unless
//! `force` (pinning again after upstream changed a file).

use crate::fetch;
use crate::files::{contents_of, hash_file, unpack_tar_bz2, Hashed};
use anyhow::{bail, Context};
use std::path::{Path, PathBuf};
use tolmachuk_core::models::{Catalogue, Contents, Package, PackageFile, Unpack};

#[derive(Debug, Clone, Default)]
pub struct PinOptions {
    /// Packages to pin; empty = all.
    pub ids: Vec<String>,
    /// Models folders to take files from instead of downloading them.
    pub local: Vec<PathBuf>,
    /// Pin files that are already pinned, and accept a changed SHA-256.
    pub force: bool,
    /// Download Hugging Face files instead of reading their size and SHA-256
    /// from the server.
    pub download: bool,
    /// No network at all (tests): a file not found locally is an error.
    pub offline: bool,
    /// Where downloads and unpacking go (removed afterwards).
    pub work_dir: PathBuf,
}

/// Pins `text` (a catalogue) and returns the new text.
pub fn pin(text: &str, opts: &PinOptions, log: &mut dyn FnMut(&str)) -> anyhow::Result<String> {
    let cat = Catalogue::parse(text)?;
    for id in &opts.ids {
        if cat.get(id).is_none() {
            bail!("no package {id:?} in the catalogue");
        }
    }
    let mut doc: toml_edit::DocumentMut = text.parse().context("parsing the catalogue")?;
    std::fs::create_dir_all(&opts.work_dir)?;
    for (i, p) in cat.packages.iter().enumerate() {
        if !opts.ids.is_empty() && !opts.ids.contains(&p.id) {
            continue;
        }
        for (j, f) in p.files.iter().enumerate() {
            let name = f.file_name();
            if f.contents_pinned() && !opts.force {
                log(&format!("{}: {name}: already pinned", p.id));
                continue;
            }
            let (got, contents) = match f.unpack {
                Some(Unpack::TarBz2) => {
                    let (h, c) = pin_archive(p, f, opts, log)?;
                    (h, Some(c))
                }
                None => (pin_plain(p, f, opts, log)?, None),
            };
            if !f.sha256.is_empty() && f.sha256 != got.sha256 {
                let msg = format!(
                    "{}: {name} has SHA-256 {}, but the catalogue has {}: upstream changed the file, or it is damaged",
                    p.id, got.sha256, f.sha256
                );
                if !opts.force {
                    bail!("{msg} (pin again with --force to accept it)");
                }
                log(&format!("warning: {msg}; accepted (--force)"));
            }
            let t = file_table(&mut doc, i, j)?;
            set(t, "size", (got.size as i64).into());
            set(t, "sha256", got.sha256.clone().into());
            if let Some(c) = contents {
                let mut it = toml_edit::InlineTable::new();
                it.insert("files", (c.files as i64).into());
                it.insert("size", (c.size as i64).into());
                it.insert("sha256", c.sha256.clone().into());
                set(t, "contents", toml_edit::Value::InlineTable(it));
                log(&format!("{}: {name}: {} bytes, {} files unpacked ({} bytes)", p.id, got.size, c.files, c.size));
            } else {
                log(&format!("{}: {name}: {} bytes", p.id, got.size));
            }
        }
    }
    let out = doc.to_string();
    Catalogue::parse(&out).context("the pinned catalogue does not parse")?;
    Ok(out)
}

/// Sets `key`, keeping the old value's spacing and trailing comment.
fn set(t: &mut toml_edit::Table, key: &str, mut value: toml_edit::Value) {
    if let Some(old) = t.get(key).and_then(|i| i.as_value()) {
        *value.decor_mut() = old.decor().clone();
    }
    t[key] = toml_edit::Item::Value(value);
}

fn file_table(doc: &mut toml_edit::DocumentMut, i: usize, j: usize) -> anyhow::Result<&mut toml_edit::Table> {
    doc.get_mut("package")
        .and_then(|p| p.as_array_of_tables_mut())
        .and_then(|a| a.get_mut(i))
        .and_then(|p| p.get_mut("files"))
        .and_then(|f| f.as_array_of_tables_mut())
        .and_then(|a| a.get_mut(j))
        .context("the catalogue must write packages and files as [[package]] / [[package.files]]")
}

fn is_hf(url: &str) -> bool {
    url.contains("huggingface.co/") && url.contains("/resolve/")
}

fn find_local(opts: &PinOptions, rel: &[PathBuf]) -> Option<PathBuf> {
    opts.local.iter().flat_map(|d| rel.iter().map(move |r| d.join(r))).find(|p| p.is_file())
}

fn download(f: &PackageFile, opts: &PinOptions, log: &mut dyn FnMut(&str)) -> anyhow::Result<(PathBuf, Hashed)> {
    let dest = opts.work_dir.join(f.file_name());
    log(&format!("  downloading {}", f.url));
    let h = fetch::download(&f.url, &dest, &mut |done, total| match total {
        Some(t) => eprint!("\r  {} / {} MB   ", done >> 20, t >> 20),
        None => eprint!("\r  {} MB   ", done >> 20),
    });
    eprintln!();
    match h {
        Ok(h) => Ok((dest, h)),
        Err(e) => {
            let _ = std::fs::remove_file(&dest);
            Err(e)
        }
    }
}

fn pin_plain(p: &Package, f: &PackageFile, opts: &PinOptions, log: &mut dyn FnMut(&str)) -> anyhow::Result<Hashed> {
    let name = f.file_name();
    let server = |log: &mut dyn FnMut(&str)| -> anyhow::Result<Option<Hashed>> {
        if opts.offline || !is_hf(&f.url) {
            return Ok(None);
        }
        let m = fetch::hf_metadata(&f.url)?;
        if m.is_none() {
            log(&format!("  {name}: the server reports no size and SHA-256"));
        }
        Ok(m)
    };
    if let Some(path) = find_local(opts, &[Path::new(&p.install_dir).join(name), PathBuf::from(name)]) {
        log(&format!("  hashing {}", path.display()));
        let h = hash_file(&path)?;
        if let Some(m) = server(log)? {
            if m != h {
                bail!("{}: {} is {h:?}, but the server reports {m:?}", p.id, path.display());
            }
        }
        return Ok(h);
    }
    if opts.offline {
        bail!("{}: {name} is not in the local folders", p.id);
    }
    if !opts.download {
        if let Some(m) = server(log)? {
            log(&format!("  {name}: size and SHA-256 from the server"));
            return Ok(m);
        }
    }
    let (path, h) = download(f, opts, log)?;
    let _ = std::fs::remove_file(path);
    Ok(h)
}

fn pin_archive(
    p: &Package,
    f: &PackageFile,
    opts: &PinOptions,
    log: &mut dyn FnMut(&str),
) -> anyhow::Result<(Hashed, Contents)> {
    let name = f.file_name();
    let (archive, hashed, temporary) = match find_local(opts, &[PathBuf::from(name)]) {
        Some(path) => {
            log(&format!("  hashing {}", path.display()));
            let h = hash_file(&path)?;
            (path, h, false)
        }
        None if opts.offline => bail!("{}: {name} is not in the local folders", p.id),
        None => {
            let (path, h) = download(f, opts, log)?;
            (path, h, true)
        }
    };
    let unpacked = opts.work_dir.join(format!("unpack-{}", p.id));
    let _ = std::fs::remove_dir_all(&unpacked);
    let result = (|| -> anyhow::Result<Contents> {
        let top = unpack_tar_bz2(&archive, &unpacked)?;
        if top != [p.install_dir.as_str()] {
            bail!("{}: {name} unpacks to {top:?}, not into one folder {:?}", p.id, p.install_dir);
        }
        contents_of(&unpacked.join(&p.install_dir))
    })();
    let _ = std::fs::remove_dir_all(&unpacked);
    if temporary {
        let _ = std::fs::remove_file(&archive);
    }
    let contents = result?;
    // say whether a copy installed by hand (or by the script) is the same
    for dir in &opts.local {
        let installed = dir.join(&p.install_dir);
        if installed.is_dir() {
            let same = contents_of(&installed).map(|c| c == contents).unwrap_or(false);
            let verdict = if same { "matches" } else { "differs from" };
            log(&format!("  {} {verdict} the archive", installed.display()));
        }
    }
    Ok((hashed, contents))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::hash_bytes;
    use crate::files::tests::{tar_bz2, TempDir};

    const CATALOGUE: &str = "\
# a comment that must stay
[[package]]
id = \"ast-x\"
name = \"X\"
role = \"ast\"
kind = \"llama_ast\"
source_languages = [\"en\"]
target_languages = [\"ru\"]
install_dir = \"x-dir\"

[[package.files]]
url = \"https://example.invalid/r/resolve/abc/x.gguf\"
size = 0   # bytes
sha256 = \"\"

[[package]]
id = \"tts-v\"
name = \"V\"
role = \"tts\"
kind = \"sherpa_tts\"
languages = [\"ru\"]
install_dir = \"voice\"

[[package.files]]
url = \"https://example.invalid/voice.tar.bz2\"
sha256 = \"\"
unpack = \"tar.bz2\"
";

    fn setup(t: &TempDir) -> PinOptions {
        let local = t.0.join("models");
        std::fs::create_dir_all(local.join("x-dir")).unwrap();
        std::fs::write(local.join("x-dir/x.gguf"), b"weights").unwrap();
        std::fs::write(local.join("voice.tar.bz2"), tar_bz2(&[("voice/m.onnx", b"onnx"), ("voice/t.txt", b"tok")]))
            .unwrap();
        std::fs::create_dir_all(local.join("voice")).unwrap();
        std::fs::write(local.join("voice/m.onnx"), b"onnx").unwrap();
        std::fs::write(local.join("voice/t.txt"), b"tok").unwrap();
        PinOptions { local: vec![local], offline: true, work_dir: t.0.join("work"), ..Default::default() }
    }

    #[test]
    fn pins_in_place_and_keeps_comments() {
        let t = TempDir::new("pin");
        let opts = setup(&t);
        let mut lines = Vec::new();
        let out = pin(CATALOGUE, &opts, &mut |l| lines.push(l.to_string())).unwrap();
        assert!(out.starts_with("# a comment that must stay\n"), "{out}");
        assert!(out.contains("# bytes"), "{out}");
        let cat = Catalogue::parse(&out).unwrap();
        let x = &cat.get("ast-x").unwrap().files[0];
        assert_eq!((x.size, x.sha256.as_str()), (7, hash_bytes(b"weights").as_str()));
        let v = &cat.get("tts-v").unwrap().files[0];
        assert!(v.is_pinned());
        let c = v.contents.as_ref().unwrap();
        assert_eq!((c.files, c.size), (2, 7));
        let listing = format!("{}  m.onnx\n{}  t.txt\n", hash_bytes(b"onnx"), hash_bytes(b"tok"));
        assert_eq!(c.sha256, hash_bytes(listing.as_bytes()));
        assert!(lines.iter().any(|l| l.ends_with("matches the archive")), "{lines:?}");
        assert!(!opts.work_dir.join("unpack-tts-v").exists());

        // pinned already: nothing changes
        let again = pin(&out, &opts, &mut |_| {}).unwrap();
        assert_eq!(again, out);
    }

    #[test]
    fn a_changed_file_is_an_error_unless_forced() {
        let t = TempDir::new("pin-changed");
        let opts = setup(&t);
        let wrong = CATALOGUE.replacen("sha256 = \"\"", &format!("sha256 = \"{}\"", "a".repeat(64)), 1);
        let e = pin(&wrong, &opts, &mut |_| {}).unwrap_err();
        assert!(format!("{e:#}").contains("upstream changed"), "{e:#}");
        let forced = PinOptions { force: true, ..opts };
        let out = pin(&wrong, &forced, &mut |_| {}).unwrap();
        assert!(out.contains(&hash_bytes(b"weights")));
    }

    #[test]
    fn an_archive_must_unpack_into_its_folder() {
        let t = TempDir::new("pin-folder");
        let opts = setup(&t);
        std::fs::write(opts.local[0].join("voice.tar.bz2"), tar_bz2(&[("voice/m", b"1"), ("other/n", b"2")])).unwrap();
        let only = PinOptions { ids: vec!["tts-v".into()], ..opts };
        let e = pin(CATALOGUE, &only, &mut |_| {}).unwrap_err();
        assert!(format!("{e:#}").contains("not into one folder"), "{e:#}");
        let e = pin(CATALOGUE, &PinOptions { ids: vec!["nope".into()], ..only }, &mut |_| {}).unwrap_err();
        assert!(e.to_string().contains("no package"), "{e}");
    }
}
