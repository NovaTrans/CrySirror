// SPDX-License-Identifier: MPL-2.0
//! DXBC container: chunk table, input/output signatures and the shader
//! bytecode chunk (SHDR for SM4, SHEX for SM5).
use anyhow::{Context, Result, bail, ensure};

/// Component type of a signature element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComponentType {
    Uint,
    Sint,
    Float,
}

/// One input or output signature element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SigElement {
    pub semantic: String,
    pub index: u32,
    /// D3D_NAME system value (0 = none, 1 = position, 64 = target, ...).
    pub system_value: u32,
    pub component: ComponentType,
    pub register: u32,
    pub mask: u8,
    /// Components the shader actually reads (inputs) or never writes
    /// (outputs, inverted in D3D); informational.
    pub used: u8,
    pub stream: u32,
}

impl SigElement {
    /// Semantic key used to link stages (`TEXCOORD`, 3).
    pub fn key(&self) -> (String, u32) {
        (self.semantic.to_ascii_uppercase(), self.index)
    }
    /// First component of the register this element occupies.
    pub fn first_component(&self) -> u32 {
        self.mask.trailing_zeros().min(3)
    }
    pub fn component_count(&self) -> u32 {
        self.mask.count_ones().max(1)
    }
}

pub struct Container<'a> {
    pub inputs: Vec<SigElement>,
    pub outputs: Vec<SigElement>,
    /// SHDR/SHEX payload (version token first).
    pub code: &'a [u8],
}

fn word(b: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(b.get(at..at + 4).context("truncated DXBC")?.try_into()?))
}

fn signature(chunk: &[u8], stride: usize) -> Result<Vec<SigElement>> {
    let count = word(chunk, 0)? as usize;
    ensure!(count <= 128, "DXBC signature element count {count}");
    let base = 8;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let at = base + i * stride;
        let (stream, at) = if stride >= 28 { (word(chunk, at)?, at + 4) } else { (0, at) };
        let name_at = word(chunk, at)? as usize;
        let name = chunk.get(name_at..).context("DXBC semantic name")?;
        let end = name.iter().position(|&c| c == 0).context("unterminated semantic name")?;
        let component = match word(chunk, at + 12)? {
            1 => ComponentType::Uint,
            2 => ComponentType::Sint,
            3 => ComponentType::Float,
            other => bail!("DXBC signature component type {other}"),
        };
        out.push(SigElement {
            semantic: String::from_utf8_lossy(&name[..end]).into_owned(),
            index: word(chunk, at + 4)?,
            system_value: word(chunk, at + 8)?,
            component,
            register: word(chunk, at + 16)?,
            mask: *chunk.get(at + 20).context("DXBC signature mask")?,
            used: *chunk.get(at + 21).context("DXBC signature mask")?,
            stream,
        });
    }
    Ok(out)
}

impl<'a> Container<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self> {
        ensure!(bytes.get(..4) == Some(b"DXBC"), "not a DXBC container");
        let size = word(bytes, 24)? as usize;
        ensure!(size <= bytes.len() && size >= 32, "DXBC container size");
        let bytes = &bytes[..size];
        let count = word(bytes, 28)? as usize;
        ensure!(count <= 64, "DXBC chunk count");
        let (mut inputs, mut outputs, mut code) = (None, None, None);
        for i in 0..count {
            let at = word(bytes, 32 + 4 * i)? as usize;
            let fourcc = bytes.get(at..at + 4).context("DXBC chunk")?;
            let len = word(bytes, at + 4)? as usize;
            let data = bytes.get(at + 8..at + 8 + len).context("DXBC chunk extends past the container")?;
            match fourcc {
                b"ISGN" => inputs = Some(signature(data, 24)?),
                b"ISG1" => inputs = Some(signature(data, 32)?),
                b"OSGN" => outputs = Some(signature(data, 24)?),
                b"OSG5" => outputs = Some(signature(data, 28)?),
                b"SHDR" | b"SHEX" => code = Some(data),
                _ => {}
            }
        }
        Ok(Self { inputs: inputs.unwrap_or_default(), outputs: outputs.unwrap_or_default(), code: code.context("DXBC without shader bytecode")? })
    }
}
