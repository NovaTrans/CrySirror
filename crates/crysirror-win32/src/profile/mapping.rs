// SPDX-License-Identifier: MPL-2.0
//! Application-owned IniFileMapping keys. Mapping lookup uses the basename,
//! even when the caller supplies an unrelated absolute directory.
use super::ProfileValue;
use crate::registry::{NOT_FOUND, Registry, UNSUPPORTED, Value};
use crysirror_core::service::ClientStorage;
type Result<T> = std::result::Result<T, u32>;

fn with_key<T>(
    reg: &mut Registry,
    s: &dyn ClientStorage,
    root: u32,
    path: &[u16],
    create: bool,
    f: impl FnOnce(&mut Registry, u32) -> Result<T>,
) -> Result<Option<T>> {
    let opened = reg.open(
        s,
        root,
        path,
        if create { 3 } else { 1 },
        create.then_some((false, &[][..])),
    );
    let h = match opened {
        Ok((h, _)) => h,
        Err(NOT_FOUND) => return Ok(None),
        Err(e) => return Err(e),
    };
    let result = f(reg, h);
    reg.close(h)?;
    result.map(Some)
}

fn string(reg: &Registry, s: &dyn ClientStorage, h: u32, key: &[u16]) -> Result<Option<Vec<u16>>> {
    match reg.query(s, h, key) {
        Ok(v) if v.ty == 1 => Ok(Some(
            v.data
                .chunks_exact(2)
                .map(|p| u16::from_le_bytes([p[0], p[1]]))
                .take_while(|&u| u != 0)
                .collect(),
        )),
        Ok(_) | Err(NOT_FOUND) => Ok(None),
        Err(e) => Err(e),
    }
}
pub(super) struct Mapping {
    root: u32,
    path: Vec<u16>,
    pub(super) disk_fallback: bool,
    pub(super) mirror: bool,
}

impl Mapping {
    pub(super) fn find(
        reg: &mut Registry,
        s: &dyn ClientStorage,
        file: &str,
        section: Option<&[u16]>,
        key: Option<&[u16]>,
    ) -> Result<Option<Self>> {
        let base = file.rsplit(['/', '\\']).next().unwrap_or(file);
        let file_key =
            format!("Software\\Microsoft\\Windows NT\\CurrentVersion\\IniFileMapping\\{base}")
                .encode_utf16()
                .collect::<Vec<_>>();
        let target = with_key(reg, s, 0x80000002, &file_key, false, |reg, h| {
            let section = section.ok_or(UNSUPPORTED)?;
            let key = key.ok_or(UNSUPPORTED)?;
            if let Some(value) = with_key(reg, s, h, section, false, |reg, child| {
                match string(reg, s, child, key)? {
                    Some(p) => Ok(Some(p)),
                    None => string(reg, s, child, &[]),
                }
            })? {
                return Ok(value);
            }
            if let Some(path) = string(reg, s, h, section)? {
                return Ok(Some(path));
            }
            let mut path = string(reg, s, h, &[])?;
            if let Some(p) = &mut path {
                p.push(92);
                p.extend(section);
            }
            Ok(path)
        })?
        .flatten();
        let Some(target) = target else {
            return Ok(None);
        };
        let mut spec = target.as_slice();
        let (mut mirror, mut disk_fallback) = (false, true);
        while let Some((&c, rest)) = spec.split_first() {
            match c {
                33 => mirror = true,
                64 => disk_fallback = false,
                35 => return Err(UNSUPPORTED),
                _ => break,
            }
            spec = rest;
        }
        let (root, path) = match spec {
            [85, 83, 82, 58, rest @ ..] => (0x80000001, rest.to_vec()),
            [83, 89, 83, 58, rest @ ..] => {
                let mut p: Vec<u16> = "Software\\".encode_utf16().collect();
                p.extend(rest);
                (0x80000002, p)
            }
            _ => return Err(UNSUPPORTED),
        };
        Ok(Some(Self {
            root,
            path,
            disk_fallback,
            mirror,
        }))
    }
    pub(super) fn read(
        &self,
        reg: &mut Registry,
        s: &dyn ClientStorage,
        key: &[u16],
    ) -> Result<Option<ProfileValue>> {
        Ok(with_key(reg, s, self.root, &self.path, false, |reg, h| {
            string(reg, s, h, key)
        })?
        .flatten()
        .map(ProfileValue::Text))
    }

    pub(super) fn write(
        &self,
        reg: &mut Registry,
        s: &dyn ClientStorage,
        key: &[u16],
        val: Option<&[u16]>,
        disk: impl FnOnce() -> Result<bool>,
    ) -> Result<bool> {
        with_key(reg, s, self.root, &self.path, true, |reg, h| {
            let old = if self.mirror {
                match reg.query(s, h, key) {
                    Ok(v) => Some(v),
                    Err(NOT_FOUND) => None,
                    Err(e) => return Err(e),
                }
            } else {
                None
            };
            if let Some(words) = val {
                let data = words
                    .iter()
                    .copied()
                    .chain([0])
                    .flat_map(u16::to_le_bytes)
                    .collect();
                reg.set(s, h, key, Value { ty: 1, data })?;
            } else {
                reg.delete_value(s, h, key)?;
            }
            if self.mirror
                && let Err(e) = disk()
            {
                if let Some(old) = old {
                    reg.set(s, h, key, old)?;
                } else {
                    reg.delete_value(s, h, key)?;
                }
                return Err(e);
            }
            Ok(true)
        })?
        .ok_or(NOT_FOUND)
    }
}
