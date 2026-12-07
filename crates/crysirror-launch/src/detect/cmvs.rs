// SPDX-License-Identifier: MPL-2.0
//! CMVS/CVNS install layout detection using `crysirror-cmvs-native`'s built-in
//! profile registry over scoped [`SourcePath`] (supporting local, NFS, and SMB).
use super::*;
use crysirror_cmvs_native::{
    host::{
        filesystem::{File, HostFile, HostFs, Metadata, OpenOptions, resolve_under_with_fs},
        settings::Configuration,
    },
    profile::Registry,
};
use std::{
    ffi::OsString,
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
};

const VIRTUAL_ROOT: &str = "/game";

struct SourcePathHostFs {
    root: SourcePath,
}

impl SourcePathHostFs {
    fn resolve(&self, path: &Path) -> io::Result<SourcePath> {
        let raw = path
            .to_str()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "non-UTF-8 path"))?;
        let normalized = raw.replace('\\', "/");
        let mut parts = Vec::new();
        for component in Path::new(&normalized).components() {
            match component {
                Component::RootDir | Component::CurDir => {}
                Component::Normal(part) => {
                    parts.push(part.to_str().ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidInput, "non-UTF-8 path component")
                    })?);
                }
                Component::ParentDir | Component::Prefix(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "CMVS detection path escapes root",
                    ));
                }
            }
        }
        let Some((&"game", rest)) = parts.split_first() else {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "CMVS detection path outside virtual root",
            ));
        };
        let mut out = self.root.clone();
        for part in rest {
            out = out.join(part);
        }
        Ok(out)
    }

    fn canonical_virtual(&self, path: &Path) -> io::Result<(SourcePath, PathBuf)> {
        let joined = self.resolve(path)?;
        let canonical = joined
            .canonicalize()
            .map_err(|e| io::Error::new(io::ErrorKind::NotFound, e.to_string()))?;
        if !canonical.starts_with(&self.root) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "CMVS detection path resolves outside root",
            ));
        }
        let rel = canonical
            .strip_prefix(&self.root)
            .map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e.to_string()))?;
        let mut vpath = PathBuf::from(VIRTUAL_ROOT);
        for c in rel.components() {
            if let Component::Normal(part) = c {
                vpath.push(part);
            }
        }
        Ok((canonical, vpath))
    }
}

struct ReadOnlySourceFile(crate::source_path::SourceFile);

impl Read for ReadOnlySourceFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for ReadOnlySourceFile {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::from(io::ErrorKind::PermissionDenied))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for ReadOnlySourceFile {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.0.seek(pos)
    }
}

impl HostFile for ReadOnlySourceFile {
    fn metadata(&self) -> io::Result<Metadata> {
        let m = self.0.metadata()?;
        Ok(Metadata {
            len: m.len(),
            is_file: m.is_file(),
            is_dir: m.is_dir(),
            is_symlink: false,
        })
    }

    fn sync_all(&self) -> io::Result<()> {
        Ok(())
    }

    fn try_lock(&self) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::PermissionDenied))
    }
}

impl HostFs for SourcePathHostFs {
    fn open(&self, path: &Path, options: &OpenOptions) -> io::Result<File> {
        if options.write || options.create || options.create_new || options.truncate {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        let (canonical, _) = self.canonical_virtual(path)?;
        let file = crate::source_path::SourceFile::open(canonical)?;
        Ok(File::from_host(Box::new(ReadOnlySourceFile(file))))
    }

    fn metadata(&self, path: &Path) -> io::Result<Metadata> {
        let (canonical, _) = self.canonical_virtual(path)?;
        let m = canonical.metadata()?;
        Ok(Metadata {
            len: m.len(),
            is_file: m.is_file(),
            is_dir: m.is_dir(),
            is_symlink: false,
        })
    }

    fn symlink_metadata(&self, path: &Path) -> io::Result<Metadata> {
        self.metadata(path)
    }

    fn try_exists(&self, path: &Path) -> io::Result<bool> {
        match self.metadata(path) {
            Ok(_) => Ok(true),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(err),
        }
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        Ok(self.canonical_virtual(path)?.1)
    }

    fn absolute(&self, path: &Path) -> io::Result<PathBuf> {
        let _ = self.resolve(path)?;
        Ok(path.to_path_buf())
    }

    fn create_dir_all(&self, _: &Path) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::PermissionDenied))
    }

    fn remove_file(&self, _: &Path) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::PermissionDenied))
    }

    fn rename(&self, _: &Path, _: &Path) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::PermissionDenied))
    }

    fn read_dir_names(&self, dir: &Path) -> io::Result<Option<Vec<OsString>>> {
        let (canonical, _) = self.canonical_virtual(dir)?;
        let mut names = Vec::new();
        for entry in canonical.read_dir()? {
            names.push(entry?.file_name());
        }
        Ok(Some(names))
    }
}

pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    let has_cfg = find(names, "cmvs.cfg").is_some() || find(names, "cvns.cfg").is_some();
    if !has_cfg {
        return Ok(None);
    }
    let root = dir.canonicalize()?;
    let fs = SourcePathHostFs { root };
    let vroot = Path::new(VIRTUAL_ROOT);
    let game = Registry::builtin()
        .identify_game_with_fs(&fs, vroot, None)
        .map_err(|e| anyhow::anyhow!("CMVS/CVNS identification failed: {e}"))?;
    let profile = game.selection.profile;

    let cfg_name = profile.config_file_name();
    let cfg_path = resolve_under_with_fs(&fs, vroot, cfg_name.as_bytes())
        .map_err(|e| anyhow::anyhow!("CMVS configuration {cfg_name}: {e}"))?;
    let cfg = Configuration::read_with_fs(&fs, &cfg_path)?
        .context("CMVS configuration missing")?;
    let screen = cfg
        .screen_size_for_profile(profile)
        .map_err(|e| anyhow::anyhow!("CMVS screen size: {e}"))?
        .pixels();
    ensure!(
        screen.iter().all(|axis| (1..=8192).contains(axis)),
        "CMVS native canvas size"
    );

    Ok(Some(Plan {
        engine: if profile.is_cvns() { "CVNS" } else { "CMVS" },
        project: project(
            name,
            screen,
            "cmvs",
            json!({
                "profile": profile.id,
                "screen": screen,
            }),
        ),
        profiles: Default::default(),
        mounts: Vec::new(),
        evidence: Vec::new(),
    }))
}
