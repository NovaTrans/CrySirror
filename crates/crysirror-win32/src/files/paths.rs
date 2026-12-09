// SPDX-License-Identifier: MPL-2.0
//! DOS lexical paths are UTF-16. Converting them to storage capabilities is
//! a separate operation: a UNC name can be expanded without mounting a share.
use super::{Files, Result};
use crysirror_core::path::{Mount, VfsPath};

const SEP: u16 = b'\\' as u16;
const DOT: u16 = b'.' as u16;
const SPACE: u16 = b' ' as u16;

pub struct FullPath {
    pub words: Vec<u16>,
    pub file_part: Option<usize>,
}

fn device_stem(part: &[u16]) -> Option<&[u16]> {
    let mut stem = part.split(|c| matches!(*c, 46 | 58)).next()?;
    while stem.last() == Some(&SPACE) {
        stem = &stem[..stem.len() - 1];
    }
    let mut bytes = [0; 7];
    let out = bytes.get_mut(..stem.len())?;
    for (out, c) in out.iter_mut().zip(stem) {
        *out = u8::try_from(*c).ok()?.to_ascii_uppercase();
    }
    let reserved = matches!(
        &*out,
        b"NUL" | b"PRN" | b"AUX" | b"CON" | b"CONIN$" | b"CONOUT$"
    ) || matches!(
        &*out,
        [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
    );
    reserved.then_some(stem)
}

impl Files {
    pub fn current_directory(&self) -> String {
        format!("C:\\{}", self.cwd.replace('/', "\\"))
    }

    /// Return the filename offset in UTF-16 units, including for names which
    /// cannot be represented in the host filesystem's Unicode encoding.
    pub fn full_path(&self, input: &[u16]) -> Result<FullPath> {
        if input.is_empty() || input.iter().all(|&c| c == SPACE) {
            return Err(161);
        }
        if input.len() >= 32767 || input.contains(&0) {
            return Err(206);
        }
        let input: Vec<_> = input
            .iter()
            .map(|c| if *c == 47 { SEP } else { *c })
            .collect();
        let drive = input.get(1) == Some(&58) && matches!(input[0], 65..=90 | 97..=122);
        let mut rest = if drive { &input[2..] } else { &input[..] };
        let unc = !drive && rest.starts_with(&[SEP, SEP]);
        let mut fixed_components = 0;
        let mut components: Vec<Vec<u16>> = Vec::new();
        let mut words = if unc {
            rest = &rest[2..];
            if matches!(rest.first(), Some(&DOT) | Some(&63)) && (rest.len() == 1 || rest[1] == SEP)
            {
                let marker = rest[0];
                rest = &rest[1..];
                vec![SEP, SEP, marker, SEP]
            } else {
                fixed_components = 2;
                vec![SEP, SEP]
            }
        } else {
            if let Some(stem) = rest.rsplit(|&c| c == SEP).next().and_then(device_stem) {
                let mut words = vec![SEP, SEP, DOT, SEP];
                words.extend_from_slice(stem);
                return Ok(FullPath {
                    words,
                    file_part: None,
                });
            }
            let relative = !rest.starts_with(&[SEP]);
            let same_drive = !drive || matches!(input[0], 67 | 99);
            if relative && same_drive {
                components.extend(
                    self.cwd
                        .split('/')
                        .filter(|p| !p.is_empty())
                        .map(|p| p.encode_utf16().collect()),
                );
            }
            let letter = if drive && !(relative && same_drive) {
                input[0]
            } else {
                67
            };
            vec![letter, 58, SEP]
        };
        let mut trailing = rest.ends_with(&[SEP]);
        let mut parts = rest.split(|&c| c == SEP).peekable();
        while let Some(mut part) = parts.next() {
            if part.is_empty() || part == [DOT] {
                continue;
            }
            if part == [DOT, DOT] {
                if components.len() > fixed_components {
                    components.pop();
                }
                continue;
            }
            if parts.peek().is_none() {
                while matches!(part.last(), Some(&DOT) | Some(&SPACE)) {
                    part = &part[..part.len() - 1];
                }
                if part.is_empty() {
                    trailing = true;
                    continue;
                }
            } else if part.ends_with(&[DOT]) {
                part = &part[..part.len() - 1];
            }
            components.push(part.to_vec());
        }
        let mut file_part = None;
        for (i, part) in components.iter().enumerate() {
            if words.last() != Some(&SEP) {
                words.push(SEP);
            }
            if i >= fixed_components {
                file_part = Some(words.len());
            }
            words.extend_from_slice(part);
        }
        if trailing {
            if words.last() != Some(&SEP) {
                words.push(SEP);
            }
            file_part = None;
        }
        if words.len() >= 32767 {
            return Err(206);
        }
        Ok(FullPath { words, file_part })
    }

    pub fn drive_type(
        &self,
        storage: &dyn crysirror_core::service::ClientStorage,
        name: Option<&str>,
    ) -> u32 {
        if name.is_none_or(|name| self.is_directory(storage, name)) {
            3
        } else {
            1
        }
    }

    pub fn is_directory(
        &self,
        storage: &dyn crysirror_core::service::ClientStorage,
        name: &str,
    ) -> bool {
        let Ok(rel) = self.relative_directory(name) else {
            return false;
        };
        if rel.is_empty() {
            return true;
        }
        let Ok(path) = VfsPath::new(Mount::Save, &rel) else {
            return false;
        };
        super::directory(storage, &path).is_ok()
    }

    pub fn relative_directory(&self, name: &str) -> Result<String> {
        let full = self.full_path(&name.encode_utf16().collect::<Vec<_>>())?;
        let full = String::from_utf16(&full.words).map_err(|_| 123u32)?;
        if full.starts_with("\\\\") {
            return Err(53);
        }
        if !matches!(full.as_bytes().first(), Some(b'C' | b'c')) {
            return Err(15);
        }
        let rel = full[3..].trim_end_matches('\\').replace('\\', "/");
        if rel.contains(['*', '?', '<', '>', '"', '|', ':']) {
            return Err(123);
        }
        if !rel.is_empty() {
            VfsPath::new(Mount::Save, &rel).map_err(|_| 123u32)?;
        }
        Ok(rel)
    }

    pub fn disk_name(&self, name: &str) -> Result<VfsPath> {
        if name.is_empty() {
            return Err(3);
        }
        if name.ends_with(['/', '\\']) {
            return Err(5);
        }
        let rel = self.relative_directory(name)?;
        if rel.is_empty() {
            return Err(5);
        }
        VfsPath::new(Mount::Save, &rel).map_err(|_| 123)
    }
}
