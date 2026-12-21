//! Installing, checking and removing the catalogue's packages in a models
//! folder.
//!
//! Layout of the models folder:
//! - `<install_dir>/`: one installed package, with a `.tolmachuk-package`
//!   marker naming it and the SHA-256 of the files it came from;
//! - `.downloads/<sha256>.part`: downloads in progress, kept when one is
//!   cancelled or broken and resumed next time. Named by the file's SHA-256,
//!   so a changed catalogue never resumes the wrong bytes;
//! - `.tmp-<id>/`: a package being unpacked and checked, renamed into place
//!   when complete, so a package is either installed or absent;
//! - `.tolmachuk-lock`: held while one process changes the folder.
//!
//! Packages that `scripts/download-models.sh` put into the legacy folder
//! ([`legacy_models_dir`]) are found too: they count as installed (not
//! verified) when their files have the pinned sizes, and `verify` marks them.

use crate::fetch::{self, Cancelled, Mirrors, Retries};
use crate::files::{contents_of, hash_file, unpack_tar_bz2};
use crate::sys::{self, DirLock};
use anyhow::{bail, Context};
use serde::{Deserialize, Serialize};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tolmachuk_core::models::{
    default_models_dir, legacy_models_dir, other_models_dirs, Catalogue, Contents, InstallState, InstalledPackage, ModelsEvent,
    Package, PackageFile, PACKAGE_MARKER,
};

pub const DOWNLOADS: &str = ".downloads";

/// Receives the events of a download or an import; `Break` cancels it.
pub type Events<'a> = &'a mut dyn FnMut(ModelsEvent) -> ControlFlow<()>;

type FreeSpace = Box<dyn Fn(&Path) -> anyhow::Result<u64> + Send + Sync>;

pub struct Installer {
    /// Where packages are installed.
    pub dir: PathBuf,
    /// Also searched for installed packages; nothing is installed there.
    pub legacy: Option<PathBuf>,
    /// Other Tolmachuk models folders, searched too (the system's own, when
    /// `dir` is another one): packages there are used and can be removed,
    /// but nothing new goes there.
    pub also: Vec<PathBuf>,
    pub mirrors: Mirrors,
    pub retries: Retries,
    /// At most one progress event per file this often (and one at its end).
    pub progress_every: Duration,
    /// Free bytes on a folder's volume (replaced in tests).
    pub free_space: FreeSpace,
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Marker {
    id: String,
    /// The pinned SHA-256 of the package's files, in catalogue order.
    sha256: Vec<String>,
    /// What its archive unpacked to, when the catalogue does not pin that:
    /// later checks compare against it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    contents: Option<Contents>,
}

pub use tolmachuk_core::models::Verified;

impl Installer {
    /// The models folder `dir`, with the legacy folder searched too (when it
    /// is another folder).
    pub fn new(dir: PathBuf) -> Installer {
        let legacy = legacy_models_dir().filter(|l| l != &dir);
        let also = other_models_dirs(&dir).into_iter().filter(|s| Some(s) != legacy.as_ref()).collect();
        Installer {
            dir,
            legacy,
            also,
            mirrors: Mirrors::default(),
            retries: Retries::default(),
            progress_every: Duration::from_millis(250),
            free_space: Box::new(sys::free_space),
        }
    }

    /// [`default_models_dir`], with the mirrors from the environment.
    pub fn for_this_computer() -> Installer {
        Installer { mirrors: Mirrors::from_env(), ..Installer::new(default_models_dir()) }
    }

    fn part_path(&self, f: &PackageFile) -> PathBuf {
        self.dir.join(DOWNLOADS).join(format!("{}.part", f.sha256))
    }

    fn bases(&self) -> Vec<(&Path, bool)> {
        let mut v = vec![(self.dir.as_path(), false)];
        v.extend(self.also.iter().map(|d| (d.as_path(), false)));
        if let Some(l) = &self.legacy {
            v.push((l.as_path(), true));
        }
        v
    }

    /// Where `p` is, and in what state. Cheap: sizes only, no hashing.
    pub fn status(&self, p: &Package) -> InstalledPackage {
        let partial_bytes = if p.files.iter().all(|f| !f.sha256.is_empty()) {
            p.files.iter().filter_map(|f| std::fs::metadata(self.part_path(f)).ok()).map(|m| m.len()).sum()
        } else {
            0
        };
        let row = |state, dir: Option<PathBuf>, legacy| InstalledPackage {
            id: p.id.clone(),
            state,
            dir,
            legacy,
            partial_bytes,
            download_bytes: p.download_size(),
            installed_bytes: p.installed_size(),
        };
        let mut found = Vec::new();
        for (base, legacy) in self.bases() {
            let target = base.join(&p.install_dir);
            if !target.is_dir() {
                continue;
            }
            let state = match read_marker(&target) {
                Some(m) if m.id == p.id && m.sha256 == pinned_shas(p) => InstallState::Installed,
                Some(m) if m.id == p.id => InstallState::Outdated,
                _ if sizes_match(p, &target) => InstallState::Unverified,
                _ => InstallState::Incomplete,
            };
            found.push(row(state, Some(target), legacy));
        }
        let usable = found.iter().position(|r| r.state.is_usable());
        match usable {
            Some(i) => found.swap_remove(i),
            None if !found.is_empty() => found.swap_remove(0),
            None => row(InstallState::Absent, None, false),
        }
    }

    pub fn list(&self, cat: &Catalogue) -> Vec<InstalledPackage> {
        cat.packages.iter().map(|p| self.status(p)).collect()
    }

    fn packages<'a>(cat: &'a Catalogue, ids: &[String]) -> anyhow::Result<Vec<&'a Package>> {
        ids.iter()
            .map(|id| {
                let p = cat.get(id).with_context(|| format!("no package {id:?} in the catalogue"))?;
                if !p.is_pinned() {
                    bail!("{id}: its files are not pinned in the catalogue (tolmachukd models pin {id})");
                }
                Ok(p)
            })
            .collect()
    }

    /// Removes what a killed run left: `.tmp-*` and `.old-*` folders.
    fn clean_stale(&self) {
        if let Ok(rd) = std::fs::read_dir(&self.dir) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with(".tmp-") || name.starts_with(".old-") {
                    let _ = std::fs::remove_dir_all(e.path());
                }
            }
        }
    }

    fn check_space(&self, need: u64) -> anyhow::Result<()> {
        std::fs::create_dir_all(&self.dir).with_context(|| format!("creating {}", self.dir.display()))?;
        let free = (self.free_space)(&self.dir)?;
        if need > free {
            bail!(
                "not enough disk space in {}: {} needed, {} free",
                self.dir.display(),
                gb(need),
                gb(free)
            );
        }
        Ok(())
    }

    /// Downloads and installs packages `ids`. Installed ones (and ones found
    /// not verified, e.g. from the script) are skipped, unless `reinstall`
    /// (repairing a package `verify` found damaged). Before any download
    /// it checks that the disk has room for the downloads and what archives
    /// unpack to.
    pub fn download(&self, cat: &Catalogue, ids: &[String], reinstall: bool, events: Events) -> anyhow::Result<()> {
        let pkgs = Self::packages(cat, ids)?;
        let _lock = DirLock::acquire(&self.dir)?;
        self.clean_stale();
        let mut todo = Vec::new();
        for p in pkgs {
            let s = self.status(p);
            let state = if reinstall { InstallState::Absent } else { s.state };
            match state {
                InstallState::Installed => {
                    emit(events, ModelsEvent::Skipped { package: p.id.clone(), reason: "installed".into() })?
                }
                InstallState::Unverified => emit(
                    events,
                    ModelsEvent::Skipped {
                        package: p.id.clone(),
                        reason: format!(
                            "found in {}, not verified (tolmachukd models verify {})",
                            s.dir.as_deref().unwrap_or(Path::new("?")).display(),
                            p.id
                        ),
                    },
                )?,
                _ => {
                    if !todo.iter().any(|t: &&Package| t.id == p.id) {
                        todo.push(p)
                    }
                }
            }
        }
        let have = |f: &PackageFile| std::fs::metadata(self.part_path(f)).map(|m| m.len().min(f.size)).unwrap_or(0);
        let files = || todo.iter().flat_map(|p| p.files.iter());
        let remaining: u64 = files().map(|f| f.size - have(f)).sum();
        let unpacked: u64 = files().filter_map(PackageFile::unpacked_size).sum();
        self.check_space(remaining + unpacked)?;
        emit(events, ModelsEvent::Start { packages: todo.iter().map(|p| p.id.clone()).collect(), total: remaining })?;
        let overall_total: u64 = files().map(|f| f.size).sum();
        let mut overall_done = 0u64;
        for p in &todo {
            let mut fill = |f: &PackageFile, part: &Path, events: Events| -> anyhow::Result<()> {
                let url = self.mirrors.map(&f.url);
                let mut last: Option<Instant> = None;
                let base = overall_done;
                fetch::download_resumable(&url, part, f.size, self.retries, &mut |n| {
                    let due = last.is_none_or(|t| t.elapsed() >= self.progress_every);
                    if !(due || n == f.size) {
                        return ControlFlow::Continue(());
                    }
                    last = Some(Instant::now());
                    events(ModelsEvent::Progress {
                        package: p.id.clone(),
                        file: f.file_name().to_string(),
                        done: n,
                        total: f.size,
                        overall_done: base + n,
                        overall_total,
                    })
                })?;
                overall_done += f.size;
                Ok(())
            };
            self.install_one(p, &mut fill, events)?;
        }
        emit(events, ModelsEvent::Done)?;
        Ok(())
    }

    /// Fills each file's `.part` with `fill`, checks it, and installs the
    /// package (see the module docs).
    fn install_one(
        &self,
        p: &Package,
        fill: &mut dyn FnMut(&PackageFile, &Path, Events) -> anyhow::Result<()>,
        events: Events,
    ) -> anyhow::Result<()> {
        let downloads = self.dir.join(DOWNLOADS);
        std::fs::create_dir_all(&downloads).with_context(|| format!("creating {}", downloads.display()))?;
        for f in &p.files {
            let part = self.part_path(f);
            fill(f, &part, events)?;
            emit(events, ModelsEvent::Verifying { package: p.id.clone(), file: f.file_name().into() })?;
            let h = hash_file(&part)?;
            if h.sha256 != f.sha256 || h.size != f.size {
                let _ = std::fs::remove_file(&part);
                bail!(
                    "{}: {} has SHA-256 {} ({} bytes), expected {} ({} bytes): the download is damaged or \
                     the file changed upstream; it was deleted, try again",
                    p.id,
                    f.file_name(),
                    h.sha256,
                    h.size,
                    f.sha256,
                    f.size
                );
            }
        }
        let tmp = self.dir.join(format!(".tmp-{}", p.id));
        let _ = std::fs::remove_dir_all(&tmp);
        let result = self.stage(p, &tmp, events);
        if result.is_err() {
            // keep checked downloads for the next try
            for f in p.files.iter().filter(|f| f.unpack.is_none()) {
                let staged = tmp.join(&p.install_dir).join(f.file_name());
                if staged.is_file() {
                    let _ = std::fs::rename(&staged, self.part_path(f));
                }
            }
            let _ = std::fs::remove_dir_all(&tmp);
        }
        let target = result?;
        for f in p.files.iter().filter(|f| f.unpack.is_some()) {
            let _ = std::fs::remove_file(self.part_path(f));
        }
        emit(events, ModelsEvent::Installed { package: p.id.clone(), dir: target })?;
        Ok(())
    }

    /// Unpacks or moves the checked `.part` files into `tmp`, checks the
    /// result, marks it, and renames it into place.
    fn stage(&self, p: &Package, tmp: &Path, events: Events) -> anyhow::Result<PathBuf> {
        let stage = tmp.join(&p.install_dir);
        std::fs::create_dir_all(&stage)?;
        let mut recorded = None;
        for f in &p.files {
            let part = self.part_path(f);
            match (&f.unpack, &f.contents) {
                (Some(_), Some(contents)) => {
                    emit(events, ModelsEvent::Unpacking { package: p.id.clone(), file: f.file_name().into() })?;
                    let top = unpack_tar_bz2(&part, tmp)?;
                    if top != [p.install_dir.as_str()] {
                        bail!("{}: {} unpacks to {top:?}, not into one folder {:?}", p.id, f.file_name(), p.install_dir);
                    }
                    let got = contents_of(&stage)?;
                    if &got != contents {
                        bail!(
                            "{}: {} unpacked to {} files ({} bytes) that differ from the catalogue's {} files ({} bytes)",
                            p.id,
                            f.file_name(),
                            got.files,
                            got.size,
                            contents.files,
                            contents.size
                        );
                    }
                }
                // the archive's SHA-256 was checked; what it unpacks to is
                // recorded for later checks
                (Some(_), None) => {
                    emit(events, ModelsEvent::Unpacking { package: p.id.clone(), file: f.file_name().into() })?;
                    let top = unpack_tar_bz2(&part, tmp)?;
                    if top != [p.install_dir.as_str()] {
                        bail!("{}: {} unpacks to {top:?}, not into one folder {:?}", p.id, f.file_name(), p.install_dir);
                    }
                    recorded = Some(contents_of(&stage)?);
                }
                (None, _) => rename_retry(&part, &stage.join(f.file_name()))?,
            }
        }
        write_marker(&stage, p, recorded)?;
        let target = self.dir.join(&p.install_dir);
        let old = self.dir.join(format!(".old-{}", p.id));
        if target.exists() {
            let _ = std::fs::remove_dir_all(&old);
            rename_retry(&target, &old)
                .with_context(|| format!("{} is in use (is tolmachukd running?)", target.display()))?;
        }
        if let Err(e) = rename_retry(&stage, &target) {
            if old.exists() {
                let _ = std::fs::rename(&old, &target);
            }
            return Err(e);
        }
        let _ = std::fs::remove_dir_all(&old);
        let _ = std::fs::remove_dir_all(tmp);
        Ok(target)
    }

    /// Hashes an installed package's files against the catalogue. When they
    /// all match, the folder is marked as installed (this adopts a folder the
    /// script filled).
    pub fn verify(&self, p: &Package) -> anyhow::Result<Verified> {
        let _lock = DirLock::acquire(&self.dir)?;
        let dir = self.status(p).dir.with_context(|| format!("{} is not installed", p.id))?;
        let problems = check_files(p, &dir)?;
        if problems.is_empty() {
            write_marker(&dir, p, read_marker(&dir).and_then(|m| m.contents))?;
        } else if read_marker(&dir).is_some() {
            // no longer what was installed
            let _ = std::fs::remove_file(dir.join(PACKAGE_MARKER));
        }
        Ok(Verified { id: p.id.clone(), dir, problems })
    }

    /// Deletes an installed package from the models folder, and its partial
    /// downloads. The script's folder is left alone unless `legacy`: configs
    /// written by hand point there. A folder that Tolmachuk did not install (no
    /// marker) is deleted only if its files are the package's, or with
    /// `force`.
    pub fn remove(&self, p: &Package, force: bool, legacy: bool) -> anyhow::Result<Option<PathBuf>> {
        let _lock = DirLock::acquire(&self.dir)?;
        for f in p.files.iter().filter(|f| !f.sha256.is_empty()) {
            let _ = std::fs::remove_file(self.part_path(f));
        }
        let ours = std::iter::once(&self.dir).chain(&self.also).map(|d| d.join(&p.install_dir)).find(|d| d.is_dir());
        let dir = if let Some(ours) = ours {
            ours
        } else {
            match self.legacy.as_ref().map(|l| l.join(&p.install_dir)).filter(|d| d.is_dir()) {
                Some(d) if legacy => d,
                Some(d) => bail!(
                    "{} is in the script's folder ({}), which configs written by hand use; pass --legacy to delete it there",
                    p.id,
                    d.display()
                ),
                None => return Ok(None),
            }
        };
        let marked = read_marker(&dir).is_some_and(|m| m.id == p.id);
        if !marked && !force {
            let problems = check_files(p, &dir)?;
            if !problems.is_empty() {
                bail!(
                    "{} does not hold {} as the catalogue pins it ({}); delete it yourself, or pass --force",
                    dir.display(),
                    p.id,
                    problems.join("; ")
                );
            }
        }
        std::fs::remove_dir_all(&dir).map_err(|e| {
            let hint = if e.kind() == std::io::ErrorKind::PermissionDenied {
                " (a file is in use: is tolmachukd running?)"
            } else {
                ""
            };
            anyhow::anyhow!("deleting {}: {e}{hint}", dir.display())
        })?;
        Ok(Some(dir))
    }

    /// Installs packages from files copied by hand (a computer without
    /// internet): `path` is a downloaded file, or a folder holding the
    /// catalogue's files by name (also under `<install_dir>/`) or an
    /// unpacked package folder named as its `install_dir`. The files are
    /// copied, never moved, and checked like downloads. `ids` limits it to
    /// those packages. Returns the packages installed (installed ones are
    /// skipped).
    pub fn import(&self, cat: &Catalogue, path: &Path, ids: &[String], events: Events) -> anyhow::Result<Vec<String>> {
        let candidates: Vec<&Package> = if ids.is_empty() {
            cat.packages.iter().filter(|p| p.is_pinned()).collect()
        } else {
            Self::packages(cat, ids)?
        };
        let _lock = DirLock::acquire(&self.dir)?;
        self.clean_stale();
        let is_file = path.is_file();
        let mut imported = Vec::new();
        let mut found = 0;
        for p in candidates {
            let find = |f: &PackageFile| -> Option<PathBuf> {
                let name = f.file_name();
                if is_file {
                    return (path.file_name().is_some_and(|n| n == name)).then(|| path.to_path_buf());
                }
                [path.join(name), path.join(&p.install_dir).join(name)].into_iter().find(|c| c.is_file())
            };
            let sources: Option<Vec<PathBuf>> = p.files.iter().map(find).collect();
            let unpacked = if is_file || p.files.iter().all(|f| f.unpack.is_none()) {
                None
            } else if path.file_name().is_some_and(|n| n == p.install_dir.as_str()) {
                Some(path.to_path_buf())
            } else {
                Some(path.join(&p.install_dir)).filter(|d| d.is_dir())
            };
            if sources.is_none() && unpacked.is_none() {
                continue;
            }
            found += 1;
            if self.status(p).state == InstallState::Installed {
                emit(events, ModelsEvent::Skipped { package: p.id.clone(), reason: "installed".into() })?;
                continue;
            }
            match (sources, unpacked) {
                (Some(sources), _) => {
                    let unpacked_size: u64 = p.files.iter().filter_map(PackageFile::unpacked_size).sum();
                    self.check_space(p.download_size() + unpacked_size)?;
                    let mut fill = |f: &PackageFile, part: &Path, events: Events| -> anyhow::Result<()> {
                        let i = p.files.iter().position(|x| x.url == f.url).expect("own file");
                        std::fs::copy(&sources[i], part)
                            .with_context(|| format!("copying {}", sources[i].display()))?;
                        emit(
                            events,
                            ModelsEvent::Progress {
                                package: p.id.clone(),
                                file: f.file_name().into(),
                                done: f.size,
                                total: f.size,
                                overall_done: f.size,
                                overall_total: f.size,
                            },
                        )
                    };
                    self.install_one(p, &mut fill, events)?;
                }
                (None, Some(src)) => {
                    self.check_space(p.installed_size())?;
                    self.import_unpacked(p, &src, events)?;
                }
                (None, None) => unreachable!(),
            }
            imported.push(p.id.clone());
        }
        if found == 0 && !ids.is_empty() {
            bail!("found none of {} in {}", ids.join(", "), path.display());
        }
        if found == 0 {
            bail!("found no files of a catalogue package in {}", path.display());
        }
        emit(events, ModelsEvent::Done)?;
        Ok(imported)
    }

    /// Copies an unpacked package folder into place, if its files are the
    /// package's.
    fn import_unpacked(&self, p: &Package, src: &Path, events: Events) -> anyhow::Result<()> {
        let expected = p.files[0]
            .contents
            .as_ref()
            .with_context(|| format!("{}: its unpacked files are not pinned, so a folder cannot be checked: download it", p.id))?;
        let got = contents_of(src)?;
        if &got != expected {
            bail!("{}: {} is not the package: its files differ from the catalogue's", p.id, src.display());
        }
        let tmp = self.dir.join(format!(".tmp-{}", p.id));
        let _ = std::fs::remove_dir_all(&tmp);
        let result = (|| -> anyhow::Result<PathBuf> {
            let stage = tmp.join(&p.install_dir);
            copy_tree(src, &stage)?;
            if &contents_of(&stage)? != expected {
                bail!("{}: the copy of {} differs from it", p.id, src.display());
            }
            write_marker(&stage, p, None)?;
            let target = self.dir.join(&p.install_dir);
            if target.exists() {
                bail!("{} exists; remove it first (tolmachukd models remove {})", target.display(), p.id);
            }
            rename_retry(&stage, &target)?;
            Ok(target)
        })();
        let _ = std::fs::remove_dir_all(&tmp);
        let target = result?;
        emit(events, ModelsEvent::Installed { package: p.id.clone(), dir: target })?;
        Ok(())
    }
}

fn emit(events: Events, e: ModelsEvent) -> anyhow::Result<()> {
    match events(e) {
        ControlFlow::Continue(()) => Ok(()),
        ControlFlow::Break(()) => Err(Cancelled.into()),
    }
}

fn pinned_shas(p: &Package) -> Vec<String> {
    p.files.iter().map(|f| f.sha256.clone()).collect()
}

fn read_marker(dir: &Path) -> Option<Marker> {
    serde_json::from_str(&std::fs::read_to_string(dir.join(PACKAGE_MARKER)).ok()?).ok()
}

fn write_marker(dir: &Path, p: &Package, contents: Option<Contents>) -> anyhow::Result<()> {
    let m = Marker { id: p.id.clone(), sha256: pinned_shas(p), contents };
    let path = dir.join(PACKAGE_MARKER);
    std::fs::write(&path, serde_json::to_string_pretty(&m)? + "\n").with_context(|| format!("writing {}", path.display()))
}

/// Files of the pinned sizes, by name or (archives) by count and total.
fn sizes_match(p: &Package, dir: &Path) -> bool {
    p.files.iter().all(|f| match &f.contents {
        Some(c) => count_files(dir).is_ok_and(|(n, size)| n == c.files && size == c.size),
        // nothing to compare an unmarked folder with
        None if f.unpack.is_some() => false,
        None => std::fs::metadata(dir.join(f.file_name())).is_ok_and(|m| m.is_file() && m.len() == f.size),
    })
}

fn count_files(dir: &Path) -> anyhow::Result<(u64, u64)> {
    fn walk(d: &Path, top: bool, acc: &mut (u64, u64)) -> std::io::Result<()> {
        for e in std::fs::read_dir(d)? {
            let e = e?;
            if top && e.file_name() == PACKAGE_MARKER {
                continue;
            }
            let m = std::fs::symlink_metadata(e.path())?;
            if m.is_dir() {
                walk(&e.path(), false, acc)?;
            } else {
                acc.0 += 1;
                acc.1 += m.len();
            }
        }
        Ok(())
    }
    let mut acc = (0, 0);
    walk(dir, true, &mut acc)?;
    Ok(acc)
}

/// What differs between an installed folder and the catalogue (hashes every
/// file).
fn check_files(p: &Package, dir: &Path) -> anyhow::Result<Vec<String>> {
    let mut problems = Vec::new();
    let recorded = read_marker(dir).and_then(|m| m.contents);
    for f in &p.files {
        match f.contents.as_ref().or(if f.unpack.is_some() { recorded.as_ref() } else { None }) {
            Some(c) => {
                let got = contents_of(dir)?;
                if &got != c {
                    problems.push(format!(
                        "its files differ from {}'s: {} files, {} bytes; expected {} files, {} bytes",
                        f.file_name(),
                        got.files,
                        got.size,
                        c.files,
                        c.size
                    ));
                }
            }
            None if f.unpack.is_some() => {
                problems.push(format!("there is no record of the files {} unpacked to", f.file_name()))
            }
            None => {
                let path = dir.join(f.file_name());
                if !path.is_file() {
                    problems.push(format!("{} is missing", f.file_name()));
                    continue;
                }
                let h = hash_file(&path)?;
                if h.sha256 != f.sha256 || h.size != f.size {
                    problems.push(format!("{} differs (SHA-256 {}, {} bytes)", f.file_name(), h.sha256, h.size));
                }
            }
        }
    }
    Ok(problems)
}

fn copy_tree(src: &Path, dest: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dest)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let m = std::fs::symlink_metadata(e.path())?;
        let to = dest.join(e.file_name());
        if m.is_dir() {
            copy_tree(&e.path(), &to)?;
        } else if m.is_file() {
            if e.file_name() == PACKAGE_MARKER {
                continue;
            }
            std::fs::copy(e.path(), &to).with_context(|| format!("copying {}", e.path().display()))?;
        } else {
            bail!("{} is a link or a special file", e.path().display());
        }
    }
    Ok(())
}

/// A rename, tried again for a few seconds while the file is in use (on
/// Windows a virus scanner often holds a file just written).
fn rename_retry(from: &Path, to: &Path) -> anyhow::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && tries < 20 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(250));
            }
            Err(e) => return Err(anyhow::Error::new(e).context(format!("moving {} to {}", from.display(), to.display()))),
        }
    }
}

fn gb(b: u64) -> String {
    if b >= 1_000_000_000 {
        format!("{:.2} GB", b as f64 / 1e9)
    } else {
        format!("{} MB", b.div_ceil(1_000_000))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::hash_bytes;
    use crate::files::tests::{tar_bz2, TempDir};
    use crate::testserver::Server;
    use tolmachuk_core::models::Contents;

    /// Bytes that do not compress to nothing.
    fn bytes(n: usize, seed: u8) -> Vec<u8> {
        (0..n).map(|i| ((i as u32).wrapping_mul(2654435761) >> 13) as u8 ^ seed).collect()
    }

    struct Fixture {
        _t: TempDir,
        server: Server,
        cat: Catalogue,
        models: PathBuf,
        legacy: PathBuf,
        weights: Vec<u8>,
        mmproj: Vec<u8>,
        voice_files: Vec<(&'static str, Vec<u8>)>,
        archive: Vec<u8>,
    }

    fn contents(files: &[(&str, Vec<u8>)]) -> Contents {
        let entries: Vec<(String, String)> = files.iter().map(|(p, b)| (p.to_string(), hash_bytes(b))).collect();
        Contents {
            files: files.len() as u64,
            size: files.iter().map(|(_, b)| b.len() as u64).sum(),
            sha256: hash_bytes(Contents::listing(&entries).as_bytes()),
        }
    }

    /// A catalogue of an `ast` package with two plain files on "Hugging
    /// Face" and a voice archive on "GitHub", both served by a local server
    /// (through a redirect for Hugging Face).
    fn fixture(name: &str, archive_override: Option<Vec<u8>>, weights_sha: Option<String>) -> Fixture {
        let t = TempDir::new(name);
        let weights = bytes(300_000, 1);
        let mmproj = bytes(70_000, 2);
        let voice_files = vec![("m.onnx", bytes(90_000, 3)), ("data/t.txt", b"tokens".to_vec())];
        let archive = archive_override.unwrap_or_else(|| {
            let v: Vec<(String, &[u8])> = voice_files.iter().map(|(p, b)| (format!("voice/{p}"), b.as_slice())).collect();
            tar_bz2(&v.iter().map(|(p, b)| (p.as_str(), *b)).collect::<Vec<_>>())
        });
        let server = Server::start(&[
            ("/org/repo/resolve/abc/w.gguf", &weights),
            ("/org/repo/resolve/abc/mm.gguf", &mmproj),
            ("/tts-models/voice.tar.bz2", &archive),
        ]);
        let c = contents(&voice_files);
        let text = format!(
            "[[package]]\nid='ast-x'\nname='X'\nrole='ast'\nkind='llama_ast'\nsource_languages=['en']\n\
             target_languages=['ru']\ninstall_dir='x-dir'\n\
             [[package.files]]\nurl='https://huggingface.co/org/repo/resolve/abc/w.gguf'\nsize={}\nsha256='{}'\n\
             [[package.files]]\nurl='https://huggingface.co/org/repo/resolve/abc/mm.gguf'\nsize={}\nsha256='{}'\n\
             [[package]]\nid='tts-v'\nname='V'\nrole='tts'\nkind='sherpa_tts'\nlanguages=['ru']\ninstall_dir='voice'\n\
             [[package.files]]\nurl='https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/voice.tar.bz2'\n\
             size={}\nsha256='{}'\nunpack='tar.bz2'\ncontents={{ files={}, size={}, sha256='{}' }}\n",
            weights.len(),
            weights_sha.unwrap_or_else(|| hash_bytes(&weights)),
            mmproj.len(),
            hash_bytes(&mmproj),
            archive.len(),
            hash_bytes(&archive),
            c.files,
            c.size,
            c.sha256
        );
        let cat = Catalogue::parse(&text).unwrap();
        let models = t.0.join("models");
        let legacy = t.0.join("legacy");
        Fixture { _t: t, server, cat, models, legacy, weights, mmproj, voice_files, archive }
    }

    impl Fixture {
        fn installer(&self) -> Installer {
            Installer {
                dir: self.models.clone(),
                legacy: Some(self.legacy.clone()),
                also: Vec::new(),
                mirrors: Mirrors {
                    hf: Some(format!("{}/r", self.server.base)),
                    sherpa: Some(self.server.base.clone()),
                },
                retries: Retries { max: 3, delay: Duration::ZERO },
                progress_every: Duration::ZERO,
                free_space: Box::new(|_| Ok(u64::MAX)),
            }
        }
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }
    fn collect(events: &mut Vec<ModelsEvent>) -> impl FnMut(ModelsEvent) -> ControlFlow<()> + '_ {
        |e| {
            events.push(e);
            ControlFlow::Continue(())
        }
    }

    #[test]
    fn downloads_resume_after_a_broken_connection_and_install() {
        let f = fixture("dl", None, None);
        f.server.drop_once_after("/org/repo/resolve/abc/w.gguf", 100_000);
        let inst = f.installer();
        let mut ev = Vec::new();
        inst.download(&f.cat, &ids(&["ast-x", "tts-v"]), false, &mut collect(&mut ev)).unwrap();

        let reqs = f.server.requests();
        assert!(reqs.contains(&"GET /r/org/repo/resolve/abc/w.gguf".to_string()), "{reqs:?}");
        assert!(reqs.contains(&"GET /org/repo/resolve/abc/w.gguf bytes=100000-".to_string()), "{reqs:?}");
        assert_eq!(std::fs::read(f.models.join("x-dir/w.gguf")).unwrap(), f.weights);
        assert_eq!(std::fs::read(f.models.join("x-dir/mm.gguf")).unwrap(), f.mmproj);
        assert_eq!(std::fs::read(f.models.join("voice/m.onnx")).unwrap(), f.voice_files[0].1);
        assert_eq!(std::fs::read(f.models.join("voice/data/t.txt")).unwrap(), b"tokens");
        for p in &f.cat.packages {
            assert_eq!(inst.status(p).state, InstallState::Installed, "{}", p.id);
        }
        // nothing left behind
        let left: Vec<_> = std::fs::read_dir(f.models.join(DOWNLOADS)).unwrap().collect();
        assert!(left.is_empty(), "{left:?}");
        assert!(!f.models.join(".tmp-tts-v").exists());

        assert!(matches!(&ev[0], ModelsEvent::Start { packages, total } if packages.len() == 2
            && *total == (f.weights.len() + f.mmproj.len() + f.archive.len()) as u64));
        let last_progress = ev.iter().rev().find_map(|e| match e {
            ModelsEvent::Progress { overall_done, overall_total, .. } => Some((*overall_done, *overall_total)),
            _ => None,
        });
        assert_eq!(last_progress.map(|(d, t)| d == t), Some(true));
        assert!(ev.iter().any(|e| matches!(e, ModelsEvent::Unpacking { package, .. } if package == "tts-v")));
        assert_eq!(ev.iter().filter(|e| matches!(e, ModelsEvent::Installed { .. })).count(), 2);
        assert_eq!(ev.last(), Some(&ModelsEvent::Done));

        // a second run downloads nothing
        let mut ev2 = Vec::new();
        let n = f.server.requests().len();
        inst.download(&f.cat, &ids(&["ast-x", "tts-v"]), false, &mut collect(&mut ev2)).unwrap();
        assert_eq!(f.server.requests().len(), n);
        assert_eq!(ev2.iter().filter(|e| matches!(e, ModelsEvent::Skipped { .. })).count(), 2);
    }

    #[test]
    fn cancel_keeps_the_part_file_for_next_time() {
        let f = fixture("cancel", None, None);
        let inst = f.installer();
        let mut cancel = |e: ModelsEvent| match e {
            ModelsEvent::Progress { .. } => ControlFlow::Break(()),
            _ => ControlFlow::Continue(()),
        };
        let e = inst.download(&f.cat, &ids(&["ast-x"]), false, &mut cancel).unwrap_err();
        assert!(e.is::<Cancelled>(), "{e:#}");
        let part = inst.part_path(&f.cat.get("ast-x").unwrap().files[0]);
        let have = std::fs::metadata(&part).unwrap().len();
        assert!(have > 0 && have < f.weights.len() as u64, "{have}");
        assert!(!f.models.join("x-dir").exists());
        assert!(inst.status(f.cat.get("ast-x").unwrap()).partial_bytes > 0);

        inst.download(&f.cat, &ids(&["ast-x"]), false, &mut |_| ControlFlow::Continue(())).unwrap();
        assert!(f.server.requests().contains(&format!("GET /org/repo/resolve/abc/w.gguf bytes={have}-")));
        assert_eq!(std::fs::read(f.models.join("x-dir/w.gguf")).unwrap(), f.weights);
    }

    #[test]
    fn a_wrong_checksum_installs_nothing() {
        let f = fixture("sha", None, Some("b".repeat(64)));
        let inst = f.installer();
        let e = inst.download(&f.cat, &ids(&["ast-x"]), false, &mut |_| ControlFlow::Continue(())).unwrap_err();
        assert!(format!("{e:#}").contains("damaged"), "{e:#}");
        assert!(!f.models.join("x-dir").exists());
        assert!(!inst.part_path(&f.cat.get("ast-x").unwrap().files[0]).exists());
    }

    #[test]
    fn a_malicious_archive_is_refused() {
        let evil = tar_bz2(&[("voice/m.onnx", b"x"), ("voice/../../evil.txt", b"gotcha")]);
        let f = fixture("evil", Some(evil), None);
        let inst = f.installer();
        let e = inst.download(&f.cat, &ids(&["tts-v"]), false, &mut |_| ControlFlow::Continue(())).unwrap_err();
        assert!(format!("{e:#}").contains("leaves the folder"), "{e:#}");
        assert!(!f.models.join("voice").exists());
        assert!(!f.models.join(".tmp-tts-v").exists());
        assert!(!f.models.join("evil.txt").exists() && !f._t.0.join("evil.txt").exists());
    }

    #[test]
    fn too_little_disk_space_stops_before_downloading() {
        let f = fixture("space", None, None);
        let inst = Installer { free_space: Box::new(|_| Ok(1_000)), ..f.installer() };
        let e = inst.download(&f.cat, &ids(&["ast-x", "tts-v"]), false, &mut |_| ControlFlow::Continue(())).unwrap_err();
        assert!(e.to_string().contains("not enough disk space"), "{e}");
        assert!(f.server.requests().is_empty());
    }

    #[test]
    fn verify_adopts_a_script_install_and_remove_guards_foreign_folders() {
        let f = fixture("verify", None, None);
        let inst = f.installer();
        let ast = f.cat.get("ast-x").unwrap();
        // as the script leaves it: the files, no marker, in the legacy folder
        let dir = f.legacy.join("x-dir");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("w.gguf"), &f.weights).unwrap();
        std::fs::write(dir.join("mm.gguf"), &f.mmproj).unwrap();
        let s = inst.status(ast);
        assert_eq!((s.state, s.legacy, s.dir.as_deref()), (InstallState::Unverified, true, Some(dir.as_path())));
        let v = inst.verify(ast).unwrap();
        assert!(v.problems.is_empty(), "{:?}", v.problems);
        assert_eq!(inst.status(ast).state, InstallState::Installed);
        // downloading it again does nothing
        inst.download(&f.cat, &ids(&["ast-x"]), false, &mut |_| ControlFlow::Continue(())).unwrap();
        assert!(f.server.requests().is_empty());

        // a folder of the right sizes but other bytes, not installed by us
        let voice = f.legacy.join("voice");
        for (p, b) in &f.voice_files {
            let path = voice.join(p);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, vec![b'z'; b.len()]).unwrap();
        }
        let tts = f.cat.get("tts-v").unwrap();
        assert_eq!(inst.status(tts).state, InstallState::Unverified);
        assert!(!inst.verify(tts).unwrap().problems.is_empty());
        // the script's folder only with --legacy
        let e = inst.remove(tts, true, false).unwrap_err();
        assert!(e.to_string().contains("--legacy"), "{e}");
        let e = inst.remove(tts, false, true).unwrap_err();
        assert!(e.to_string().contains("--force"), "{e}");
        assert!(voice.exists());
        assert_eq!(inst.remove(tts, true, true).unwrap().as_deref(), Some(voice.as_path()));
        assert!(!voice.exists());
        // marked by verify: removed without --force
        assert_eq!(inst.remove(ast, false, true).unwrap().as_deref(), Some(dir.as_path()));
        assert_eq!(inst.status(ast).state, InstallState::Absent);
    }

    #[test]
    fn another_models_folder_keeps_what_was_installed() {
        let f = fixture("move", None, None);
        let old = f.installer();
        old.download(&f.cat, &ids(&["ast-x"]), false, &mut |_| ControlFlow::Continue(())).unwrap();
        let asked = f.server.requests().len();
        // the models folder is now on another drive; the old one is searched too
        let new_dir = f.models.parent().unwrap().join("other-drive");
        let inst = Installer { dir: new_dir.clone(), also: vec![f.models.clone()], ..f.installer() };
        let ast = f.cat.get("ast-x").unwrap();
        let s = inst.status(ast);
        assert_eq!((s.state, s.legacy), (InstallState::Installed, false));
        assert!(s.dir.unwrap().starts_with(&f.models));
        // not downloaded again; a new package goes to the new folder
        inst.download(&f.cat, &ids(&["ast-x", "tts-v"]), false, &mut |_| ControlFlow::Continue(())).unwrap();
        assert!(f.server.requests()[asked..].iter().all(|r| !r.contains("w.gguf")), "{:?}", f.server.requests());
        assert!(inst.status(f.cat.get("tts-v").unwrap()).dir.unwrap().starts_with(&new_dir));
        // and it can be removed where it is
        assert!(inst.remove(ast, false, false).unwrap().unwrap().starts_with(&f.models));
        assert_eq!(inst.status(ast).state, InstallState::Absent);
    }

    #[test]
    fn verify_finds_damage_and_reinstall_repairs_it() {
        let f = fixture("repair", None, None);
        let inst = f.installer();
        let ast = f.cat.get("ast-x").unwrap();
        inst.download(&f.cat, &ids(&["ast-x"]), false, &mut |_| ControlFlow::Continue(())).unwrap();
        let w = f.models.join("x-dir/w.gguf");
        let mut bytes = std::fs::read(&w).unwrap();
        bytes[1000] ^= 0xff;
        std::fs::write(&w, &bytes).unwrap();
        assert_eq!(inst.status(ast).state, InstallState::Installed, "sizes alone cannot tell");
        let v = inst.verify(ast).unwrap();
        assert_eq!(v.problems.len(), 1, "{:?}", v.problems);
        assert_eq!(inst.status(ast).state, InstallState::Unverified, "the marker goes");
        inst.download(&f.cat, &ids(&["ast-x"]), true, &mut |_| ControlFlow::Continue(())).unwrap();
        assert_eq!(std::fs::read(&w).unwrap(), f.weights);
        assert_eq!(inst.status(ast).state, InstallState::Installed);
        assert!(!f.models.join(".old-ast-x").exists());
    }

    #[test]
    fn an_archive_without_pinned_files_records_them() {
        let mut f = fixture("unlisted", None, None);
        let v = f.cat.packages.iter_mut().find(|p| p.id == "tts-v").unwrap();
        v.files[0].contents = None;
        let v = v.clone();
        let inst = f.installer();
        inst.download(&f.cat, &ids(&["tts-v"]), false, &mut |_| ControlFlow::Continue(())).unwrap();
        assert_eq!(inst.status(&v).state, InstallState::Installed);
        let marker = read_marker(&f.models.join("voice")).unwrap();
        assert_eq!(marker.contents, Some(contents(&f.voice_files)));
        assert!(inst.verify(&v).unwrap().problems.is_empty());
        // a changed file is found against the record
        std::fs::write(f.models.join("voice/data/t.txt"), b"tokenz").unwrap();
        assert_eq!(inst.verify(&v).unwrap().problems.len(), 1);
        // without a marker such a folder is not taken as the package
        assert_eq!(inst.status(&v).state, InstallState::Incomplete);
    }

    #[test]
    fn outdated_when_the_catalogue_pins_other_files() {
        let f = fixture("outdated", None, None);
        let inst = f.installer();
        inst.download(&f.cat, &ids(&["ast-x"]), false, &mut |_| ControlFlow::Continue(())).unwrap();
        let mut p = f.cat.get("ast-x").unwrap().clone();
        p.files[1].sha256 = "c".repeat(64);
        assert_eq!(inst.status(&p).state, InstallState::Outdated);
    }

    #[test]
    fn imports_copied_files_and_unpacked_folders() {
        let f = fixture("import", None, None);
        let inst = f.installer();
        let usb = f._t.0.join("usb");
        std::fs::create_dir_all(usb.join("x-dir")).unwrap();
        std::fs::write(usb.join("w.gguf"), &f.weights).unwrap();
        std::fs::write(usb.join("x-dir/mm.gguf"), &f.mmproj).unwrap();
        for (p, b) in &f.voice_files {
            let path = usb.join("voice").join(p);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b).unwrap();
        }
        let got = inst.import(&f.cat, &usb, &[], &mut |_| ControlFlow::Continue(())).unwrap();
        assert_eq!(got, ["ast-x", "tts-v"]);
        for p in &f.cat.packages {
            assert_eq!(inst.status(p).state, InstallState::Installed, "{}", p.id);
        }
        assert!(usb.join("w.gguf").exists(), "copied, not moved");
        assert!(f.server.requests().is_empty());

        // a single archive file
        inst.remove(f.cat.get("tts-v").unwrap(), false, false).unwrap();
        let file = f._t.0.join("voice.tar.bz2");
        std::fs::write(&file, &f.archive).unwrap();
        assert_eq!(inst.import(&f.cat, &file, &[], &mut |_| ControlFlow::Continue(())).unwrap(), ["tts-v"]);
        // found again, already installed: skipped
        let mut ev = Vec::new();
        assert!(inst.import(&f.cat, &usb, &[], &mut collect(&mut ev)).unwrap().is_empty());
        assert_eq!(ev.iter().filter(|e| matches!(e, ModelsEvent::Skipped { .. })).count(), 2);
        let e = inst.import(&f.cat, &f._t.0.join("nothing"), &[], &mut |_| ControlFlow::Continue(())).unwrap_err();
        assert!(e.to_string().contains("found no files"), "{e}");
    }
}
