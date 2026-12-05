// SPDX-License-Identifier: MPL-2.0
//! Unity 2020.3 Windows x64 generated class-initialization guard. Both
//! fast paths converge after the exported runtime call and optional reload.
//! Only recognize a common continuation and a call to the installed export.
use crate::{burst_delegate::executable, code::Architecture, types::RegisteredTypes};
use anyhow::{Context, Result, ensure};

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Guard {
    pub consumed: usize,
    /// Must contain a resolved Il2CppClass identity at guard entry.
    pub class_register: usize,
    /// Register and metadata slot VA reloaded only on the call path. To
    /// preserve it across the join, the incoming value must denote this slot.
    pub reload: Option<(usize, u64)>,
}

/// The helper returns void. Drop these on the merged success path, plus
/// arithmetic flags and Win64 outgoing argument/shadow slots. Restore a
/// register only when the optional reload agrees with the incoming identity.
/// Nonvolatile registers and their caller-owned saved copies survive.
pub(crate) const VOLATILE: [usize; 7] = [0, 1, 2, 8, 9, 10, 11];

pub(crate) fn helper_va(types: &RegisteredTypes<'_, '_>) -> Result<u64> {
    ensure!(
        matches!(types.metadata.version(), 27 | 29) && types.arch == Architecture::Amd64,
        "unsupported IL2CPP runtime class-init ABI"
    );
    let pe = &types.pe;
    let rva = pe.export_rva("il2cpp_runtime_class_init")?;
    let thunk = executable(pe, rva, 5)?;
    ensure!(
        thunk[0] == 0xe9,
        "unsupported IL2CPP runtime class-init export"
    );
    let target = i64::from(rva) + 5 + i64::from(i32::from_le_bytes(thunk[1..5].try_into()?));
    let body = executable(
        pe,
        u32::try_from(target).context("class-init implementation outside image")?,
        0x35,
    )?;
    if types.metadata.version() == 29 {
        // In 2021.3, generated callers call the destination of the exported JMP.
        // The helper tests cctor_finished at +0xe0 against a cleared R15D.
        ensure!(
            body[0x21..0x25] == [0x45, 0x33, 0xff, 0x44]
                && body[0x28..0x31] == [0x44, 0x39, 0xb9, 0xe0, 0, 0, 0, 0x0f, 0x85],
            "unknown v29 class-init implementation"
        );
        return pe
            .image_base()
            .checked_add(u64::try_from(target)?)
            .context("class-init implementation VA overflow");
    }
    // Both early returns lead to the same epilogue: no has_cctor flag,
    // or an atomic read of cctor_finished equal to one.
    ensure!(
        body[0x13..0x1a] == [0xf6, 0x81, 0x33, 1, 0, 0, 4]
            && body[0x1a..0x1c] == [0x0f, 0x84]
            && body[0x20..0x2f]
                == [
                    0xbe, 1, 0, 0, 0, 0x8b, 0xc6, 0xf0, 0x0f, 0xb1, 0xb1, 0xe0, 0, 0, 0
                ]
            && body[0x2f..0x31] == [0x0f, 0x84]
            && 0x20 + i64::from(i32::from_le_bytes(body[0x1c..0x20].try_into()?))
                == 0x35 + i64::from(i32::from_le_bytes(body[0x31..0x35].try_into()?)),
        "IL2CPP class-init export has incompatible class state checks"
    );
    pe.image_base()
        .checked_add(u64::from(rva))
        .context("class-init export VA overflow")
}

struct Cursor<'a> {
    code: &'a [u8],
    base: u64,
    pos: usize,
}
impl Cursor<'_> {
    fn rest(&self) -> &[u8] {
        &self.code[self.pos..]
    }

    fn consume(&mut self, bytes: &[u8]) -> bool {
        if !self.rest().starts_with(bytes) {
            return false;
        }
        self.pos += bytes.len();
        true
    }

    fn displacement(&mut self) -> Result<i32> {
        let bytes = self
            .rest()
            .get(..4)
            .context("truncated class-init displacement")?;
        let delta = i32::from_le_bytes(bytes.try_into()?);
        self.pos += 4;
        Ok(delta)
    }

    fn address(&self, delta: i32) -> Result<u64> {
        self.base
            .checked_add(self.pos as u64)
            .and_then(|next| next.checked_add_signed(i64::from(delta)))
            .context("class-init address overflow")
    }

    /// TEST byte [reg+0x133],4 or CMP dword [reg+0xe0],0.
    /// Reject indexed addressing; a SIB is needed for R12.
    fn flag(&mut self, test: bool) -> Option<usize> {
        let mut candidate = Self {
            code: self.code,
            base: self.base,
            pos: self.pos,
        };
        let high = usize::from(candidate.consume(&[0x41])) * 8;
        if !candidate.consume(&[if test { 0xf6 } else { 0x83 }]) {
            return None;
        }
        let modrm = *candidate.rest().first()?;
        if modrm & 0xf8 != if test { 0x80 } else { 0xb8 } {
            return None;
        }
        candidate.pos += 1;
        let base = usize::from(modrm & 7);
        if base == 4 && (high == 0 || !candidate.consume(&[0x24])) {
            return None;
        }
        if !candidate.consume(if test {
            &[0x33, 1, 0, 0, 4]
        } else {
            &[0xe0, 0, 0, 0, 0]
        }) {
            return None;
        }
        self.pos = candidate.pos;
        Some(high + base)
    }

    fn branch(&mut self, short: u8) -> Result<usize> {
        let delta = if self.consume(&[short]) {
            let d = *self.rest().first().context("truncated class-init branch")?;
            self.pos += 1;
            i32::from(d as i8)
        } else {
            ensure!(
                self.consume(&[0x0f, short + 0x10]),
                "wrong class-init guard branch"
            );
            self.displacement()?
        };
        let end = self
            .pos
            .checked_add_signed(delta as isize)
            .context("class-init branch overflow")?;
        ensure!(
            end >= self.pos && end <= self.code.len(),
            "class-init branch outside supplied body"
        );
        Ok(end)
    }
}

/// `code` starts at the TEST (or at a CMP when has_cctor is already known).
/// Caller resolves the operand and links the actual once-per-class operation.
/// This function never infers that the tested class has no constructor.
pub(crate) fn decode(code: &[u8], pc_va: u64, helper_va: u64) -> Result<Option<Guard>> {
    let mut c = Cursor {
        code,
        base: pc_va,
        pos: 0,
    };
    let test = c.flag(true);
    let skip = if test.is_some() {
        Some(c.branch(0x74)?)
    } else {
        None
    };
    let Some(reg) = c.flag(false) else {
        ensure!(test.is_none(), "missing class constructor-finished check");
        return Ok(None);
    };
    ensure!(
        test.is_none_or(|r| r == reg),
        "class-init checks refer to different registers"
    );
    let join = c.branch(0x75)?;
    ensure!(
        skip.is_none_or(|s| s == join),
        "class-init guards do not converge"
    );
    if reg != 1 {
        let src = (reg & 7) as u8;
        let high = u8::from(reg >= 8);
        ensure!(
            c.consume(&[0x48 | high, 0x8b, 0xc8 | src])
                || c.consume(&[0x48 | high << 2, 0x89, 0xc1 | src << 3]),
            "wrong class-init RCX argument"
        );
    }
    ensure!(c.consume(&[0xe8]), "missing class-init call");
    let displacement = c.displacement()?;
    ensure!(
        c.address(displacement)? == helper_va,
        "class-init call targets a different helper"
    );
    let reload = if c.pos == join {
        None
    } else {
        let dest = (reg & 7) as u8;
        ensure!(
            c.consume(&[if reg >= 8 { 0x4c } else { 0x48 }, 0x8b, 0x05 | dest << 3]),
            "unexpected class-init continuation"
        );
        let displacement = c.displacement()?;
        Some((reg, c.address(displacement)?))
    };
    ensure!(
        c.pos == join,
        "class-init guard skips different instructions"
    );
    Ok(Some(Guard {
        consumed: c.pos,
        class_register: reg,
        reload,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    #[test]
    fn recognizes_join_and_rejects_wrong_register_condition_or_target() -> Result<()> {
        // has_cctor && !cctor_finished; source RBX is nonvolatile.
        let guard = [
            0xf6, 0x83, 0x33, 1, 0, 0, 4, 0x74, 17, 0x83, 0xbb, 0xe0, 0, 0, 0, 0, 0x75, 8, 0x48,
            0x8b, 0xcb, 0xe8, 0, 0, 0, 0,
        ];
        let pc = 0x0001_8000_0010;
        let target = pc + guard.len() as u64;
        let decoded = decode(&guard, pc, target)?.unwrap();
        assert_eq!(
            decoded,
            Guard {
                consumed: guard.len(),
                class_register: 3,
                reload: None
            }
        );
        assert!(!VOLATILE.contains(&decoded.class_register));
        assert_eq!(
            decode(&guard[9..], pc + 9, target)?.unwrap().consumed,
            guard.len() - 9
        );
        for (index, byte) in [(8, 16), (10, 0xb9), (16, 0x74), (20, 0xc8), (22, 1)] {
            let mut bad = guard;
            bad[index] = byte;
            assert!(
                decode(&bad, pc, target).is_err(),
                "accepted corrupt byte {index}"
            );
        }
        for len in 7..guard.len() {
            assert!(
                decode(&guard[..len], pc, target).is_err(),
                "accepted prefix {len}"
            );
        }
        assert!(decode(&[0x90], pc, target)?.is_none());
        Ok(())
    }

    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT"]
    fn installed_setup_class_guards_restore_only_the_joined_class_slot() -> Result<()> {
        let root = PathBuf::from(std::env::var_os("ROOM_GIRL_ROOT").context("ROOM_GIRL_ROOT")?);
        let bytes = fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        let native = fs::read(root.join("GameAssembly.dll"))?;
        let types = RegisteredTypes::parse(&crate::Metadata::parse(&bytes)?, &native)?;
        let base = types.pe.image_base();
        let helper = helper_va(&types)?;
        assert_eq!(helper - base, 0x30a2d0);
        let sites = [
            (0xd30a2f, 0xd30a4d, 1, Some(0x35060d0)),
            (0xd30a73, 0xd30a94, 0, Some(0x3480b28)),
            (0xd30ab9, 0xd30ad7, 1, Some(0x34aeb80)),
            (0xd30b27, 0xd30b48, 0, Some(0x3480390)),
            (0xd30ba6, 0xd30bbd, 1, None),
            (0xd30be0, 0xd30c01, 0, Some(0x34f2c50)),
            (0xd30c3a, 0xd30c5b, 0, Some(0x34dc668)),
            (0xd30c7e, 0xd30c9f, 0, Some(0x34dc668)),
            (0xd30cbc, 0xd30cdd, 0, Some(0x35060d0)),
            (0xd30cee, 0xd30d05, 1, None),
        ];
        for (at, join, reg, slot) in sites {
            let code = executable(&types.pe, at, 64)?;
            let guard =
                decode(code, base + u64::from(at), helper)?.context("missing installed guard")?;
            assert_eq!(at + guard.consumed as u32, join);
            assert_eq!(guard.class_register, reg);
            assert_eq!(guard.reload, slot.map(|s| (reg, base + s)));
        }
        Ok(())
    }
}
