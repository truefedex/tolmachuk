//! HTTPS downloads (rustls, through `ureq`).

use crate::files::{Hashed, Hasher};
use anyhow::{bail, Context};
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

fn agent(redirects: u32) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(30))
        .timeout_read(Duration::from_secs(120))
        .redirects(redirects)
        .user_agent(concat!("tolmachuk/", env!("CARGO_PKG_VERSION")))
        // HTTPS_PROXY / HTTP_PROXY / ALL_PROXY (not the system's proxy settings)
        .try_proxy_from_env(true)
        .build()
}

/// Downloads `url` into `dest`, hashing it on the way. `progress` gets the
/// bytes so far and the total when the server says it.
pub fn download(url: &str, dest: &Path, progress: &mut dyn FnMut(u64, Option<u64>)) -> anyhow::Result<Hashed> {
    let resp = agent(10).get(url).call().with_context(|| format!("downloading {url}"))?;
    let total = resp.header("Content-Length").and_then(|v| v.parse::<u64>().ok());
    let mut reader = resp.into_reader();
    let mut out = std::io::BufWriter::new(
        std::fs::File::create(dest).with_context(|| format!("creating {}", dest.display()))?,
    );
    let mut h = Hasher::default();
    let mut buf = vec![0u8; 1 << 16];
    let mut done = 0u64;
    let mut last = 0u64;
    loop {
        let n = reader.read(&mut buf).with_context(|| format!("downloading {url}"))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        h.update(&buf[..n]);
        done += n as u64;
        if done - last >= 8 << 20 {
            progress(done, total);
            last = done;
        }
    }
    out.flush()?;
    progress(done, total);
    let hashed = h.finish();
    if let Some(t) = total {
        if t != hashed.size {
            bail!("downloading {url}: got {} bytes of {t}", hashed.size);
        }
    }
    Ok(hashed)
}

/// Size and SHA-256 of a Hugging Face file without downloading it: its
/// `resolve` URL answers with `X-Linked-Size` and `X-Linked-ETag` (the
/// SHA-256 of a file kept in LFS or Xet). None if the server gives neither.
pub fn hf_metadata(url: &str) -> anyhow::Result<Option<Hashed>> {
    let resp = match agent(0).head(url).call() {
        Ok(r) => r,
        Err(ureq::Error::Status(code, _)) => bail!("{url}: HTTP {code}"),
        Err(e) => return Err(e).with_context(|| format!("asking {url}")),
    };
    let size = resp.header("X-Linked-Size").and_then(|v| v.trim().parse::<u64>().ok());
    let sha = resp.header("X-Linked-ETag").map(|v| v.trim().trim_start_matches("W/").trim_matches('"').to_string());
    Ok(match (size, sha) {
        (Some(size), Some(sha256)) if tolmachuk_core::models::is_sha256(&sha256) => Some(Hashed { size, sha256 }),
        _ => None,
    })
}

/// Hugging Face, as the catalogue's URLs name it.
pub const HF_BASE: &str = "https://huggingface.co";
/// sherpa-onnx's GitHub releases, as the catalogue's URLs name them.
pub const SHERPA_BASE: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download";

/// Other servers for the catalogue's files: `TOLMACHUK_HF_BASE` and
/// `TOLMACHUK_SHERPA_BASE`, as in `scripts/download-models.sh`. Tests point
/// them at a local server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Mirrors {
    pub hf: Option<String>,
    pub sherpa: Option<String>,
}

impl Mirrors {
    pub fn from_env() -> Self {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        Mirrors { hf: var("TOLMACHUK_HF_BASE"), sherpa: var("TOLMACHUK_SHERPA_BASE") }
    }
    /// `url` with its server replaced by the mirror's.
    pub fn map(&self, url: &str) -> String {
        for (base, mirror) in [(HF_BASE, &self.hf), (SHERPA_BASE, &self.sherpa)] {
            if let (Some(m), Some(rest)) = (mirror, url.strip_prefix(base)) {
                return format!("{}{rest}", m.trim_end_matches('/'));
            }
        }
        url.to_string()
    }
}

/// A download stopped by its progress callback. The `.part` file stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("cancelled")
    }
}
impl std::error::Error for Cancelled {}

/// How often a broken download is resumed.
#[derive(Debug, Clone, Copy)]
pub struct Retries {
    pub max: u32,
    /// Before the first retry; doubles each time.
    pub delay: Duration,
}

impl Default for Retries {
    fn default() -> Self {
        Retries { max: 5, delay: Duration::from_secs(2) }
    }
}

enum Failure {
    Cancelled,
    /// The server refused the range: `part` is dropped and fetched again.
    RangeRejected(anyhow::Error),
    Retry(anyhow::Error),
    Fatal(anyhow::Error),
}

/// HTTPS only, except plain HTTP to this computer (tests, a local mirror).
fn check_url(u: &url::Url) -> anyhow::Result<()> {
    let local = matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "[::1]" | "::1"));
    if u.scheme() == "https" || (u.scheme() == "http" && local) {
        Ok(())
    } else {
        bail!("refusing {u}: only HTTPS")
    }
}

/// Downloads `url` into `part` until it holds `size` bytes, resuming what it
/// already holds with an HTTP `Range` request, and again after a broken
/// connection. `progress` gets the bytes in `part`; returning `Break` stops
/// with [`Cancelled`] and keeps `part`. Checking the result's SHA-256 is the
/// caller's job.
pub fn download_resumable(
    url: &str,
    part: &Path,
    size: u64,
    retries: Retries,
    progress: &mut dyn FnMut(u64) -> std::ops::ControlFlow<()>,
) -> anyhow::Result<()> {
    let mut failures = 0;
    let mut delay = retries.delay;
    loop {
        let have = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);
        if have > size {
            std::fs::remove_file(part)?;
            continue;
        }
        if have == size {
            return Ok(());
        }
        let err = match fetch_from(url, part, have, size, progress) {
            Ok(()) => {
                let now = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);
                if now == size {
                    return Ok(());
                }
                anyhow::anyhow!("{url}: the connection closed at {now} of {size} bytes")
            }
            Err(Failure::Cancelled) => return Err(Cancelled.into()),
            Err(Failure::Fatal(e)) => return Err(e),
            Err(Failure::Retry(e)) => e,
            Err(Failure::RangeRejected(e)) => {
                let _ = std::fs::remove_file(part);
                e
            }
        };
        failures += 1;
        if failures > retries.max {
            return Err(err.context(format!("gave up after {} attempts", failures)));
        }
        std::thread::sleep(delay);
        delay *= 2;
    }
}

fn fetch_from(
    url: &str,
    part: &Path,
    have: u64,
    size: u64,
    progress: &mut dyn FnMut(u64) -> std::ops::ControlFlow<()>,
) -> Result<(), Failure> {
    if url.starts_with("file://") {
        return copy_local(url, part, have, size, progress);
    }
    let resp = get(url, have)?;
    let mut offset = have;
    let mut file = match resp.status() {
        206 => {
            let range = resp.header("Content-Range").unwrap_or("");
            if !range.starts_with(&format!("bytes {have}-")) {
                return Err(Failure::Retry(anyhow::anyhow!("{url}: asked for bytes {have}-, got {range:?}")));
            }
            std::fs::OpenOptions::new().append(true).open(part).map_err(|e| Failure::Fatal(e.into()))?
        }
        _ => {
            // the whole file: the server ignored the range, or none was asked
            offset = 0;
            std::fs::File::create(part).map_err(|e| Failure::Fatal(e.into()))?
        }
    };
    let mut reader = resp.into_reader();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                let _ = file.flush();
                return Err(Failure::Retry(anyhow::Error::new(e).context(format!("downloading {url}"))));
            }
        };
        if offset + n as u64 > size {
            drop(file);
            let _ = std::fs::remove_file(part);
            return Err(Failure::Fatal(anyhow::anyhow!("{url}: the server sent more than {size} bytes")));
        }
        file.write_all(&buf[..n]).map_err(|e| Failure::Fatal(e.into()))?;
        offset += n as u64;
        if progress(offset).is_break() {
            let _ = file.flush();
            return Err(Failure::Cancelled);
        }
    }
    file.flush().map_err(|e| Failure::Fatal(e.into()))?;
    Ok(())
}

/// A `file://` URL, which only a development catalogue may hold
/// (`Catalogue::load_dev`): copied from `have` on, like a download.
fn copy_local(
    url: &str,
    part: &Path,
    have: u64,
    size: u64,
    progress: &mut dyn FnMut(u64) -> std::ops::ControlFlow<()>,
) -> Result<(), Failure> {
    use std::io::{Seek, SeekFrom};
    let path = url::Url::parse(url)
        .ok()
        .and_then(|u| u.to_file_path().ok())
        .ok_or_else(|| Failure::Fatal(anyhow::anyhow!("{url}: not a file path")))?;
    let fatal = |e: std::io::Error| Failure::Fatal(anyhow::Error::new(e).context(format!("copying {}", path.display())));
    let mut src = std::fs::File::open(&path).map_err(fatal)?;
    if src.metadata().map_err(fatal)?.len() != size {
        return Err(Failure::Fatal(anyhow::anyhow!("{}: not {size} bytes", path.display())));
    }
    src.seek(SeekFrom::Start(have)).map_err(fatal)?;
    let mut out = std::fs::OpenOptions::new().create(true).append(true).open(part).map_err(fatal)?;
    let mut buf = vec![0u8; 1 << 16];
    let mut offset = have;
    loop {
        let n = src.read(&mut buf).map_err(fatal)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(fatal)?;
        offset += n as u64;
        if progress(offset).is_break() {
            return Err(Failure::Cancelled);
        }
    }
    Ok(())
}

/// GET with a `Range` from `have`, following redirects by hand so that each
/// hop gets the `Range` and is checked by [`check_url`].
fn get(url: &str, have: u64) -> Result<ureq::Response, Failure> {
    let agent = agent(0);
    let mut u = url::Url::parse(url).map_err(|e| Failure::Fatal(anyhow::anyhow!("{url}: {e}")))?;
    for _ in 0..10 {
        check_url(&u).map_err(Failure::Fatal)?;
        let mut req = agent.get(u.as_str());
        if have > 0 {
            req = req.set("Range", &format!("bytes={have}-"));
        }
        match req.call() {
            Ok(r) if (300..400).contains(&r.status()) => {
                let loc = r.header("Location").unwrap_or("").to_string();
                u = u.join(&loc).map_err(|e| Failure::Fatal(anyhow::anyhow!("{u}: bad redirect {loc:?}: {e}")))?;
            }
            Ok(r) => return Ok(r),
            Err(ureq::Error::Status(416, _)) => {
                // asked past the end: start again
                return Err(Failure::RangeRejected(anyhow::anyhow!("{u}: range {have}- not satisfiable")));
            }
            Err(ureq::Error::Status(code, _)) if code == 429 || code >= 500 => {
                return Err(Failure::Retry(anyhow::anyhow!("{u}: HTTP {code}")))
            }
            Err(ureq::Error::Status(code, _)) => return Err(Failure::Fatal(anyhow::anyhow!("{u}: HTTP {code}"))),
            Err(e) => return Err(Failure::Retry(anyhow::Error::new(e).context(format!("connecting to {u}")))),
        }
    }
    Err(Failure::Fatal(anyhow::anyhow!("{url}: too many redirects")))
}
