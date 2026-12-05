// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::burst_delegate::{Reader, executable, helper_target};

impl Domain<'_, '_> {
    pub(super) fn processor_count(
        &self,
        image: &str,
        token: u32,
        rva: u32,
    ) -> Result<Option<Compiled>> {
        if self.metadata.version() != 27
            || self.types.arch != il2cpp_code::Architecture::Amd64
            || image.trim_end_matches(".dll") != "mscorlib"
            || self
                .metadata
                .static_method_token(image, "System", "Environment", "get_ProcessorCount")
                .ok()
                != Some(token)
        {
            return Ok(None);
        }
        let pe = &self.types.pe;
        let thunk = helper_target(pe, rva, &[0xe9])?;
        let entry = helper_target(pe, thunk, &[0xe9])?;
        let mut d = Reader {
            base: entry,
            bytes: executable(pe, entry, 24)?,
            pc: 0,
        };
        d.take(&[0x48, 0x83, 0xec, 0x58, 0x48, 0x8d, 0x4c, 0x24, 0x20])?;
        let import = d.rel(&[0xff, 0x15], &[])?;
        let name = u32::try_from(u64::from_le_bytes(pe.rva_slice(import, 8)?.try_into()?))?
            .checked_add(2)
            .context("invalid import name")?;
        ensure!(
            pe.rva_slice(name, 14)? == b"GetSystemInfo\0",
            "unsupported processor-count import"
        );
        d.take(&[0x8b, 0x44, 0x24, 0x40, 0x48, 0x83, 0xc4, 0x58, 0xc3])?;
        let method = self
            .vm
            .shared_runtime()
            .lock()?
            .define_scalar_factory(|_| crate::clr::Runtime::processor_count())?;
        Ok(Some(Compiled {
            method,
            signature: StaticSignature {
                parameters: vec![],
                result: Primitive::I32,
            },
        }))
    }
}
