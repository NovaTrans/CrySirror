// SPDX-License-Identifier: MPL-2.0
use crate::managed::{Fields, Value as Field};

/// The cooked blobs contain a DXBC container per shader stage. Match the
/// actual vertex and pixel instructions, independent of UnityFS packaging,
/// shader object ids, DXBC reflection/debug chunks and LZ4 compression.
pub(crate) fn matches_pair(fields: &Fields, vs: (usize, u32), ps: (usize, u32)) -> bool {
    matches_programs(fields, &[vs, ps])
}

/// Match every cooked variant including repeated identical stages.
pub(crate) fn matches_programs(fields: &Fields, programs: &[(usize, u32)]) -> bool {
    fn element(fields: &Fields, key: &str, index: usize) -> Option<usize> {
        match fields.array(key)?.get(index)? {
            Field::Int(n) => (*n).try_into().ok(),
            _ => None,
        }
    }
    fn word(bytes: &[u8], offset: usize) -> Option<usize> {
        Some(
            u32::from_le_bytes(bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?)
                as usize,
        )
    }
    fn identify(fields: &Fields, programs: &[(usize, u32)]) -> Option<bool> {
        let index = fields
            .array("platforms")?
            .iter()
            .position(|p| matches!(p, Field::Int(4)))?;
        let offset = element(fields, "offsets", index)?;
        let compressed = element(fields, "compressedLengths", index)?;
        let length = element(fields, "decompressedLengths", index)?;
        if length > 64 * 1024 {
            return None;
        }
        let Field::Bytes(blob) = fields.get("compressedBlob")? else {
            return None;
        };
        let bytes =
            lz4_flex::block::decompress(blob.get(offset..offset.checked_add(compressed)?)?, length)
                .ok()?;
        let mut remaining = programs.to_vec();
        for (pos, _) in bytes
            .windows(4)
            .enumerate()
            .filter(|(_, magic)| *magic == b"DXBC")
        {
            let start = &bytes[pos..];
            let program = start.get(..word(start, 24)?)?;
            let count = word(program, 28)?;
            program.get(32..32usize.checked_add(count.checked_mul(4)?)?)?;
            for index in 0..count {
                let chunk = program.get(word(program, 32 + 4 * index)?..)?;
                if chunk.get(..4)? != b"SHDR" {
                    continue;
                }
                let instructions = chunk.get(8..8usize.checked_add(word(chunk, 4)?)?)?;
                let signature = (instructions.len(), crc32fast::hash(instructions));
                let Some(slot) = remaining.iter().position(|sig| *sig == signature) else {
                    return Some(false);
                };
                remaining.swap_remove(slot);
            }
        }
        Some(remaining.is_empty())
    }
    identify(fields, programs).unwrap_or(false)
}
