// SPDX-License-Identifier: MPL-2.0
//! `__cs('fs', op, path, ...)`: the Node `fs` of the NW.js environment. Paths
//! are relative to the game folder. Writes go to the client's save root at
//! the same relative path; reads see the save root over the read-only game
//! folder. Removing a file that exists only in the game folder records it in
//! a tombstone list in the save root, so original files are never modified.
use crate::host::{bytes_arg, err, num, s, with};
use anyhow::{Result, bail};
use boa_engine::object::builtins::{JsArray, JsArrayBuffer};
use boa_engine::{Context, JsResult, JsValue, js_string};
use crysirror_core::path::{Mount, VfsPath};
use std::collections::BTreeSet;

const TOMBSTONES: &str = ".crysirror/removed.json";

#[derive(Default)]
pub struct Overlay {
    removed: Option<BTreeSet<String>>,
}

/// A game-relative path in canonical form, or None outside the game folder.
fn canonical(p: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for seg in p.split(['/', '\\']) {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    Some(parts.join("/"))
}

impl crate::host::Bridge {
    fn removed(&mut self) -> &mut BTreeSet<String> {
        if self.fs.removed.is_none() {
            let set = VfsPath::new(Mount::Save, TOMBSTONES)
                .ok()
                .and_then(|p| self.storage.read(&p).ok())
                .and_then(|b| serde_json::from_slice::<BTreeSet<String>>(&b).ok())
                .unwrap_or_default();
            self.fs.removed = Some(set);
        }
        self.fs.removed.as_mut().unwrap()
    }
    fn save_removed(&mut self) -> Result<()> {
        let data = serde_json::to_vec(self.removed())?;
        let p = VfsPath::new(Mount::Save, TOMBSTONES)?;
        let _ = self.storage.create_directory(&VfsPath::new(Mount::Save, ".crysirror")?);
        self.storage.write_atomic(&p, &data)?;
        Ok(())
    }
    fn is_removed(&mut self, rel: &str) -> bool {
        let removed = self.removed();
        removed.contains(rel) || removed.iter().any(|r| rel.starts_with(&format!("{r}/")))
    }
    fn meta(&self, mount: Mount, rel: &str) -> Option<(bool, u64)> {
        if rel.is_empty() {
            return Some((true, 0));
        }
        if let Ok(Some(m)) = self.storage.metadata(mount, rel) {
            return Some((m.is_directory, m.size.unwrap_or(0)));
        }
        let p = VfsPath::new(mount, rel).ok()?;
        if let Ok(b) = self.storage.read(&p) {
            return Some((false, b.len() as u64));
        }
        // A directory without metadata support: one that lists entries.
        self.storage.list(mount, rel).ok().filter(|l| !l.is_empty()).map(|_| (true, 0))
    }
    /// (is directory, size) of a path in the overlay.
    pub fn fs_stat(&mut self, rel: &str) -> Option<(bool, u64)> {
        if self.is_removed(rel) {
            return None;
        }
        self.meta(Mount::Save, rel).or_else(|| self.meta(Mount::Asset, rel))
    }
    pub fn fs_read(&mut self, rel: &str) -> Option<Vec<u8>> {
        if self.is_removed(rel) {
            return None;
        }
        for mount in [Mount::Save, Mount::Asset] {
            if let Ok(p) = VfsPath::new(mount, rel)
                && let Ok(b) = self.storage.read(&p)
            {
                return Some(b.to_vec());
            }
        }
        None
    }
    fn ensure_parents(&self, rel: &str) -> Result<()> {
        let mut dir = String::new();
        let segs: Vec<&str> = rel.split('/').collect();
        for seg in &segs[..segs.len().saturating_sub(1)] {
            if !dir.is_empty() {
                dir.push('/');
            }
            dir.push_str(seg);
            let p = VfsPath::new(Mount::Save, &dir)?;
            let _ = self.storage.create_directory(&p);
        }
        Ok(())
    }
    pub fn fs_write(&mut self, rel: &str, data: &[u8], append: bool) -> Result<()> {
        if rel.is_empty() {
            bail!("EISDIR");
        }
        let mut bytes = if append { self.fs_read(rel).unwrap_or_default() } else { Vec::new() };
        bytes.extend_from_slice(data);
        self.ensure_parents(rel)?;
        self.storage.write_atomic(&VfsPath::new(Mount::Save, rel)?, &bytes)?;
        if self.removed().remove(rel) {
            self.save_removed()?;
        }
        Ok(())
    }
    pub fn fs_unlink(&mut self, rel: &str) -> Result<()> {
        let Some((dir, _)) = self.fs_stat(rel) else { bail!("ENOENT") };
        if dir {
            bail!("EISDIR");
        }
        if let Ok(p) = VfsPath::new(Mount::Save, rel)
            && self.storage.exists(&p)
        {
            self.storage.remove(&p)?;
        }
        if self.meta(Mount::Asset, rel).is_some() {
            self.removed().insert(rel.to_owned());
            self.save_removed()?;
        }
        Ok(())
    }
    pub fn fs_mkdir(&mut self, rel: &str) -> Result<()> {
        if rel.is_empty() {
            return Ok(());
        }
        self.ensure_parents(rel)?;
        let _ = self.storage.create_directory(&VfsPath::new(Mount::Save, rel)?);
        if self.removed().remove(rel) {
            self.save_removed()?;
        }
        Ok(())
    }
    pub fn fs_rmdir(&mut self, rel: &str) -> Result<()> {
        if !self.fs_list(rel).is_some_and(|l| l.is_empty()) {
            bail!("ENOTEMPTY");
        }
        if let Ok(p) = VfsPath::new(Mount::Save, rel) {
            let _ = self.storage.remove_directory(&p);
        }
        if self.meta(Mount::Asset, rel).is_some() {
            self.removed().insert(rel.to_owned());
            self.save_removed()?;
        }
        Ok(())
    }
    pub fn fs_list(&mut self, rel: &str) -> Option<Vec<String>> {
        if !self.fs_stat(rel)?.0 {
            return None;
        }
        let mut names = BTreeSet::new();
        for mount in [Mount::Save, Mount::Asset] {
            if let Ok(l) = self.storage.list(mount, rel) {
                names.extend(l);
            }
        }
        let prefix = if rel.is_empty() { String::new() } else { format!("{rel}/") };
        let names: Vec<String> = names.into_iter().filter(|n| !(rel.is_empty() && n == ".crysirror")).collect();
        Some(names.into_iter().filter(|n| !self.is_removed(&format!("{prefix}{n}"))).collect())
    }
}

/// `fs` operations; errors are returned as Node error code strings.
pub fn op(a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let sub = s(a, 0, ctx)?;
    let Some(rel) = canonical(&s(a, 1, ctx)?) else { return Ok(js_string!("EACCES").into()) };
    let code = |r: Result<()>| -> JsValue {
        match r {
            Ok(()) => JsValue::null(),
            Err(e) => {
                let m = format!("{e}");
                js_string!(if m.starts_with('E') && m.len() <= 10 { m } else { "EIO".into() }.as_str()).into()
            }
        }
    };
    match sub.as_str() {
        "stat" => {
            let st = with(|b| Ok(b.fs_stat(&rel))).map_err(err)?;
            Ok(match st {
                Some((dir, size)) => JsArray::from_iter([JsValue::from(dir), JsValue::from(size as f64)], ctx).into(),
                None => JsValue::null(),
            })
        }
        "read" => {
            let data = with(|b| Ok(b.fs_read(&rel))).map_err(err)?;
            Ok(match data {
                Some(d) => JsArrayBuffer::from_byte_block(boa_engine::object::builtins::AlignedVec::from_slice(0, &d), ctx)?.into(),
                None => JsValue::null(),
            })
        }
        "write" => {
            let data = bytes_arg(a, 2).unwrap_or_default();
            let append = a.get(3).is_some_and(|v| v.to_boolean());
            Ok(code(with(|b| Ok(b.fs_write(&rel, &data, append))).map_err(err)?))
        }
        "unlink" => Ok(code(with(|b| Ok(b.fs_unlink(&rel))).map_err(err)?)),
        "mkdir" => Ok(code(with(|b| Ok(b.fs_mkdir(&rel))).map_err(err)?)),
        "rmdir" => Ok(code(with(|b| Ok(b.fs_rmdir(&rel))).map_err(err)?)),
        "rename" | "copy" => {
            let Some(to) = canonical(&s(a, 2, ctx)?) else { return Ok(js_string!("EACCES").into()) };
            let rename = sub == "rename";
            Ok(code(
                with(|b| {
                    Ok((|| {
                        let Some(data) = b.fs_read(&rel) else { bail!("ENOENT") };
                        b.fs_write(&to, &data, false)?;
                        if rename {
                            b.fs_unlink(&rel)?;
                        }
                        Ok(())
                    })())
                })
                .map_err(err)?,
            ))
        }
        "list" => {
            let l = with(|b| Ok(b.fs_list(&rel))).map_err(err)?;
            Ok(match l {
                Some(l) => JsArray::from_iter(l.into_iter().map(|n| JsValue::from(js_string!(n.as_str()))), ctx).into(),
                None => JsValue::null(),
            })
        }
        _ => {
            let _ = num(a, 0);
            Ok(js_string!("ENOSYS").into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::canonical;
    #[test]
    fn paths_stay_inside_the_game() {
        assert_eq!(canonical("www/save/../save/file1.rpgsave").as_deref(), Some("www/save/file1.rpgsave"));
        assert_eq!(canonical("save\\global.rmmzsave").as_deref(), Some("save/global.rmmzsave"));
        assert_eq!(canonical("../outside"), None);
        assert_eq!(canonical("").as_deref(), Some(""));
    }
}
