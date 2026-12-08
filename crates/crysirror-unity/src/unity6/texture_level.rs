// SPDX-License-Identifier: MPL-2.0
use super::{Fields, ImageSurface, StreamResolver, Value};
use anyhow::{Context, Result, bail, ensure};

enum Payload {
    Inline(Vec<u8>),
    Stream {
        path: String,
        offset: u64,
        len: usize,
    },
}

/// A single authored mip, detached from the serialized object before stream I/O.
pub(crate) struct TextureLevel {
    width: u32,
    height: u32,
    format: i32,
    payload: Payload,
}

pub(crate) fn mip_count(fields: &Fields) -> i64 {
    fields.int("m_MipCount").unwrap_or_else(|| {
        if fields.bool("m_MipMap") == Some(true) {
            let size = fields
                .int("m_Width")
                .unwrap_or(1)
                .max(fields.int("m_Height").unwrap_or(1));
            i64::from(size.max(1).ilog2() + 1)
        } else {
            1
        }
    })
}

pub(crate) fn encoded_size(format: i32, w: u32, h: u32) -> Result<usize> {
    let (block, bytes) = match format {
        1 | 63 => (1, 1),
        2 => (1, 2),
        3 => (1, 3),
        4 | 5 | 14 => (1, 4),
        10 | 26 => (4, 8),
        12 | 24 | 25 | 27 => (4, 16),
        _ => bail!("unsupported Unity texture format {format}"),
    };
    Ok(usize::try_from(
        u64::from(w.div_ceil(block)) * u64::from(h.div_ceil(block)) * bytes,
    )?)
}

impl TextureLevel {
    pub(crate) fn select(fields: &Fields, mip: u32) -> Result<Self> {
        let width = fields.int("m_Width").unwrap_or(0);
        let height = fields.int("m_Height").unwrap_or(0);
        ensure!(
            (1..=16384).contains(&width) && (1..=16384).contains(&height),
            "Texture2D size {width}x{height}"
        );
        let (width, height) = (width as u32, height as u32);
        let max_levels = width.max(height).ilog2() + 1;
        let count = mip_count(fields);
        ensure!(
            (1..=i64::from(max_levels)).contains(&count) && i64::from(mip) < count,
            "Texture2D mip {mip} of {count}"
        );
        let format = i32::try_from(fields.int("m_TextureFormat").unwrap_or(-1))?;
        let mut skip = 0u64;
        let (mut w, mut h) = (width, height);
        for _ in 0..mip {
            skip += encoded_size(format, w, h)? as u64;
            w = (w / 2).max(1);
            h = (h / 2).max(1);
        }
        ensure!(
            u64::from(w) * u64::from(h) * 4 <= crysirror_image::MAX_DECODED_BYTES as u64,
            "Texture2D mip exceeds decode limit"
        );
        let len = encoded_size(format, w, h)?;
        let end = skip + len as u64;
        let payload = if let Some(s) = fields
            .fields("m_StreamData")
            .filter(|s| s.int("size").unwrap_or(0) != 0)
        {
            let size = u64::try_from(s.int("size").unwrap_or(0))?;
            ensure!(
                size <= 1 << 30 && end <= size,
                "Texture2D mip exceeds declared stream length {size}"
            );
            let start = u64::try_from(s.int("offset").unwrap_or(0))?;
            Payload::Stream {
                path: s
                    .string("path")
                    .context("missing texture stream path")?
                    .to_owned(),
                offset: start
                    .checked_add(skip)
                    .context("texture stream offset overflow")?,
                len,
            }
        } else {
            let Some(Value::Bytes(data)) = fields.get("image data") else {
                bail!("no image data")
            };
            Payload::Inline(
                data.get(usize::try_from(skip)?..usize::try_from(end)?)
                    .context("truncated inline texture mip")?
                    .to_vec(),
            )
        };
        Ok(Self {
            width: w,
            height: h,
            format,
            payload,
        })
    }

    pub(crate) fn decode(self, resolve: StreamResolver) -> Result<ImageSurface> {
        let (w, h, fmt) = (self.width, self.height, self.format);
        super::decode_texture_level(w, h, fmt, self.bytes(resolve)?)
    }

    pub(crate) fn bytes(self, resolve: StreamResolver) -> Result<Vec<u8>> {
        let data = match self.payload {
            Payload::Inline(data) => data,
            Payload::Stream { path, offset, len } => {
                let reader =
                    resolve(&path).with_context(|| format!("stream {path} not available"))?;
                ensure!(
                    offset
                        .checked_add(len as u64)
                        .context("texture range overflow")?
                        <= reader.len()?,
                    "truncated texture stream {path}"
                );
                let mut data = Vec::new();
                data.try_reserve_exact(len)?;
                data.resize(len, 0);
                crate::read_exact(reader.as_ref(), offset, &mut data)?;
                data
            }
        };
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::service::AssetReader;
    use std::sync::{Arc, Mutex};

    struct Source {
        bytes: Vec<u8>,
        reads: Mutex<Vec<(u64, usize)>>,
    }
    impl AssetReader for Source {
        fn len(&self) -> crysirror_core::Result<u64> {
            Ok(self.bytes.len() as u64)
        }
        fn read_at(&self, at: u64, out: &mut [u8]) -> crysirror_core::Result<usize> {
            let n = out
                .len()
                .min(5)
                .min(self.bytes.len().saturating_sub(at as usize));
            self.reads.lock().unwrap().push((at, n));
            out[..n].copy_from_slice(&self.bytes[at as usize..at as usize + n]);
            Ok(n)
        }
    }
    fn fields(format: i64) -> Fields {
        Fields(vec![
            ("m_Width".into(), Value::Int(4)),
            ("m_Height".into(), Value::Int(4)),
            ("m_TextureFormat".into(), Value::Int(format)),
            ("m_MipCount".into(), Value::Int(3)),
        ])
    }
    #[test]
    fn authored_stream_reads_only_requested_level_and_preserves_row_order() -> Result<()> {
        let mut bytes = vec![9; 7 + 64];
        bytes.extend(1..=16);
        bytes.extend([77; 4]);
        let src = Arc::new(Source {
            bytes,
            reads: Default::default(),
        });
        let mut f = fields(4);
        let stream = |size| {
            Value::Struct(Fields(vec![
                ("offset".into(), Value::Int(7)),
                ("size".into(), Value::Int(size)),
                ("path".into(), Value::String("map.resS".into())),
            ]))
        };
        f.0.push(("m_StreamData".into(), stream(84)));
        let resolve =
            |name: &str| (name == "map.resS").then(|| src.clone() as Arc<dyn AssetReader>);
        let p = TextureLevel::select(&f, 1)?.decode(&resolve)?;
        assert_eq!((p.width, p.height), (2, 2));
        assert_eq!(p.rgba, (9..=16).chain(1..=8).collect::<Vec<_>>());
        assert_eq!(
            *src.reads.lock().unwrap(),
            vec![(71, 5), (76, 5), (81, 5), (86, 1)]
        );
        src.reads.lock().unwrap().clear();
        assert_eq!(TextureLevel::select(&f, 2)?.decode(&resolve)?.rgba, [77; 4]);
        assert_eq!(*src.reads.lock().unwrap(), vec![(87, 4)]);
        assert!(TextureLevel::select(&f, 3).is_err());
        f.0.last_mut().unwrap().1 = stream(83);
        assert!(TextureLevel::select(&f, 2).is_err());
        assert!(TextureLevel::select(&f, 0)?.decode(&|_| None).is_err());
        Ok(())
    }
    #[test]
    fn block_mips_round_to_whole_blocks_even_below_four_texels() -> Result<()> {
        let mut f = fields(10);
        let mut blocks = vec![0; 24];
        blocks[16..18].copy_from_slice(&0xf800u16.to_le_bytes());
        f.0.push(("image data".into(), Value::Bytes(blocks)));
        let p = TextureLevel::select(&f, 2)?.decode(&|_| None)?;
        assert_eq!((p.width, p.height, p.rgba), (1, 1, vec![255, 0, 0, 255]));
        Ok(())
    }
}
