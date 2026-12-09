// SPDX-License-Identifier: GPL-3.0-or-later
//! CPZ5 layout used by the first-party CMVS profile. The index and member
//! ciphers are ported from the Shinki CMVS reader so a configured scheme can
//! open installations whose executable does not carry the x64 mode-1 table.
use super::*;

const HEADER_BYTES: u64 = 0x40;
const MAX_INDEX_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Clone)]
struct Scheme {
    secret: [u32; 24],
    md5_variant: String,
    decoder_factor: u32,
    entry_init_key: u32,
    entry_sub_key: u32,
    entry_tail_key: u8,
    entry_key_pos: u8,
    index_seed: u32,
    index_addend: u32,
    index_subtrahend: u8,
    directory_key_addend: [u32; 4],
}

impl Scheme {
    fn read(cx: &DecodeContext) -> Result<Self> {
        let p = profile(cx, "purple-software/cpz5-cmvs")?;
        let key = key_bytes(cx, "purple-software/cpz5-cmvs")?;
        let secret = key.with_bytes(|raw| {
            ensure!(raw.len() == 96, "CMVS CPZ5 secret requires 96 bytes");
            Ok(std::array::from_fn(|i| {
                u32::from_le_bytes(raw[i * 4..i * 4 + 4].try_into().unwrap())
            }))
        })?;
        Ok(Self {
            secret,
            md5_variant: p["md5_variant"]
                .as_str()
                .context("CMVS CPZ5 schema variant")?
                .into(),
            decoder_factor: num(&p, "decoder_factor")?,
            entry_init_key: num(&p, "entry_init_key")?,
            entry_sub_key: num(&p, "entry_sub_key")?,
            entry_tail_key: num(&p, "entry_tail_key")?.try_into()?,
            entry_key_pos: num(&p, "entry_key_pos")?.try_into()?,
            index_seed: num(&p, "index_seed")?,
            index_addend: num(&p, "index_addend")?,
            index_subtrahend: num(&p, "index_subtrahend")?.try_into()?,
            directory_key_addend: array(&p, "dir_key_addend")?,
        })
    }
}

fn num(p: &serde_json::Value, field: &str) -> Result<u32> {
    p[field]
        .as_u64()
        .with_context(|| format!("CMVS CPZ5 parameter {field}"))?
        .try_into()
        .with_context(|| format!("CMVS CPZ5 parameter {field}"))
}

fn array(p: &serde_json::Value, field: &str) -> Result<[u32; 4]> {
    let values = p[field]
        .as_array()
        .with_context(|| format!("CMVS CPZ5 parameter {field}"))?;
    ensure!(values.len() == 4, "CMVS CPZ5 parameter {field} length");
    let mut out = [0; 4];
    for (slot, value) in out.iter_mut().zip(values) {
        *slot = value
            .as_u64()
            .with_context(|| format!("CMVS CPZ5 parameter {field}"))?
            .try_into()
            .with_context(|| format!("CMVS CPZ5 parameter {field}"))?;
    }
    Ok(out)
}

#[derive(Clone, Copy)]
struct Header {
    directory_count: u32,
    directory_entries: usize,
    file_entries: usize,
    index_md5: [u8; 16],
    index_offset: u64,
    index_size: u64,
    master_key: u32,
    cmvs_md5: [u32; 4],
    encrypted_entries: bool,
    entry_name_offset: usize,
}

fn parse_header(source: &dyn AssetReader) -> Result<Header> {
    let length = length(source)?;
    let h = bytes(source, 0, HEADER_BYTES, HEADER_BYTES)?;
    ensure!(&h[..4] == b"CPZ5", "expected CPZ5 signature");
    const INIT: u32 = 0x923a_564c;
    let stored = le32(&h, 0x3c)?;
    ensure!(
        additive_checksum(&h[..0x3c], INIT) == stored,
        "CPZ5 header checksum"
    );
    let index_md5: [u8; 16] = h[0x10..0x20].try_into()?;
    let cmvs_md5 = [
        le32(&h, 0x20)? ^ 0x43de_7c19,
        le32(&h, 0x24)? ^ 0xcc65_f415,
        le32(&h, 0x28)? ^ 0xd016_a93c,
        le32(&h, 0x2c)? ^ 0x97a3_ba9a,
    ];
    let directory_count = (le32(&h, 4)? as i32 ^ -0x01c5_ac27) as u32;
    let directory_entries = (le32(&h, 8)? as i32 ^ 0x37f2_98e7) as u32;
    let file_entries = (le32(&h, 0x0c)? as i32 ^ 0x7a6f_3a2c) as u32;
    let index_size = u64::from(directory_entries) + u64::from(file_entries);
    ensure!(
        directory_count != 0 && index_size != 0 && index_size <= MAX_INDEX_BYTES,
        "CMVS CPZ5 index bounds"
    );
    ensure!(
        HEADER_BYTES
            .checked_add(index_size)
            .is_some_and(|end| end <= length),
        "CMVS CPZ5 index range"
    );
    Ok(Header {
        directory_count,
        directory_entries: directory_entries as usize,
        file_entries: file_entries as usize,
        index_md5,
        index_offset: HEADER_BYTES,
        index_size,
        master_key: le32(&h, 0x30)? ^ 0xae7d_39bf,
        cmvs_md5,
        encrypted_entries: (le32(&h, 0x34)? ^ 0xfb73_a955) != 0,
        entry_name_offset: 0x18,
    })
}

struct Entry {
    path: String,
    offset: u64,
    size: u64,
    key: u32,
}

fn decode_varint(data: &[u8], at: usize) -> Result<u32> {
    data.get(at..at + 4)
        .with_context(|| "CMVS CPZ5 truncated u32")?
        .try_into()
        .map(u32::from_le_bytes)
        .context("CMVS CPZ5 truncated u32")
}

fn decode_u64(data: &[u8], at: usize) -> Result<u64> {
    data.get(at..at + 8)
        .with_context(|| "CMVS CPZ5 truncated u64")?
        .try_into()
        .map(u64::from_le_bytes)
        .context("CMVS CPZ5 truncated u64")
}

fn cp932(data: &[u8]) -> Result<String> {
    let end = data
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(data.len());
    ensure!(end != 0, "CMVS CPZ5 empty string");
    let text = sjis(&data[..end])?;
    ensure!(text.len() <= 4096, "CMVS CPZ5 string length");
    Ok(text)
}

fn index_key(md5: [u32; 4], master: u32) -> [u32; 4] {
    [
        md5[0] ^ master.wrapping_add(0x76a3_bf29),
        md5[1] ^ master,
        md5[2] ^ master.wrapping_add(0x1000_0000),
        md5[3] ^ master,
    ]
}

fn parse_index(
    h: &Header,
    mut index: Vec<u8>,
    scheme: &Scheme,
    cx: &DecodeContext,
) -> Result<Vec<Entry>> {
    ensure!(
        index.len() == h.directory_entries + h.file_entries,
        "CMVS CPZ5 index layout"
    );
    ensure!(
        crysirror_resource::checksum::md5_legacy(&index) == h.index_md5,
        "CMVS CPZ5 index identity"
    );
    scheme.decrypt_index_stage_1(&mut index, h.master_key ^ 0x3795_b39a);
    let md5 = cmvs_md5(h.cmvs_md5, &scheme.md5_variant)?;
    let mut decoder = Decoder::new(scheme, h.master_key, md5[1]);
    decoder.decode(&mut index[..h.directory_entries], 0x3a);
    let mut key = index_key(md5, h.master_key);
    scheme.decrypt_directory(&mut index[..h.directory_entries], key, 0);
    decoder.initialize(h.master_key, md5[2]);
    let base = h.index_offset + h.index_size;
    let mut entries = Vec::new();
    let mut directory_offset = 0usize;
    for directory_index in 0..h.directory_count {
        let directory_size = decode_varint(&index, directory_offset)? as usize;
        ensure!(
            directory_size > 0x10 && directory_size <= h.directory_entries - directory_offset,
            "CMVS CPZ5 directory record"
        );
        let count = decode_varint(&index, directory_offset + 4)? as usize;
        ensure!(count <= 0xffff, "CMVS CPZ5 directory file count");
        limits(
            cx,
            entries
                .len()
                .checked_add(count)
                .context("CMVS CPZ5 entry count")?,
        )?;
        let entries_offset = decode_varint(&index, directory_offset + 8)? as usize;
        let directory_key = decode_varint(&index, directory_offset + 0x0c)?;
        let directory_name =
            cp932(&index[directory_offset + 0x10..directory_offset + directory_size])?;
        let next_offset = if directory_index + 1 == h.directory_count {
            h.file_entries
        } else {
            decode_varint(&index, directory_offset + directory_size + 8)? as usize
        };
        ensure!(
            entries_offset < next_offset && next_offset <= h.file_entries,
            "CMVS CPZ5 entry range"
        );
        let start = h.directory_entries + entries_offset;
        let end = h.directory_entries + next_offset;
        decoder.decode(&mut index[start..end], 0x7e);
        key = std::array::from_fn(|slot| {
            md5[slot] ^ directory_key.wrapping_add(scheme.directory_key_addend[slot])
        });
        scheme.decrypt_entries(&mut index[start..end], key, 0);
        let mut at = start;
        for _ in 0..count {
            let record_size = decode_varint(&index, at)? as usize;
            ensure!(
                record_size > h.entry_name_offset && record_size <= end - at,
                "CMVS CPZ5 entry record"
            );
            let name_at = at + h.entry_name_offset;
            let name = cp932(&index[name_at..at + record_size])?;
            let path = if directory_name.eq_ignore_ascii_case("root") {
                name
            } else {
                format!("{directory_name}/{name}")
            }
            .replace('\\', "/");
            ensure!(
                !path.starts_with('/')
                    && !path.contains(':')
                    && path
                        .split('/')
                        .all(|part| !part.is_empty() && part != "." && part != ".."),
                "CMVS CPZ5 entry path"
            );
            let offset = base
                .checked_add(decode_u64(&index, at + 4)?)
                .context("CMVS CPZ5 entry offset")?;
            let stored_size = u64::from(decode_varint(&index, at + 0x0c)?);
            let key = decode_varint(&index, at + 0x14)?.wrapping_add(directory_key);
            entries.push(Entry {
                path,
                offset,
                size: stored_size,
                key,
            });
            at += record_size;
        }
        ensure!(at == end, "CMVS CPZ5 directory count");
        directory_offset += directory_size;
    }
    ensure!(
        directory_offset == h.directory_entries,
        "CMVS CPZ5 directory table"
    );
    Ok(entries)
}

pub(super) fn open(source: &dyn AssetReader, cx: &DecodeContext) -> Result<Vec<Row>> {
    let scheme = Arc::new(Scheme::read(cx)?);
    let header = parse_header(source)?;
    let encrypted = index(source, cx, header.index_offset, header.index_size)?;
    let entries = parse_index(&header, encrypted, &scheme, cx)?;
    let md5 = cmvs_md5(header.cmvs_md5, &scheme.md5_variant)?;
    let decoder = Arc::new(Decoder::new(&scheme, md5[3], header.master_key));
    let mut rows = Vec::with_capacity(entries.len());
    for entry in entries {
        let size = sized(cx, entry.size)?;
        let path = entry.path;
        let offset = entry.offset;
        let stored = entry.size;
        let directory_count = header.directory_count;
        let entry_key = entry.key;
        let encrypted_entries = header.encrypted_entries;
        let master = header.master_key;
        let scheme = scheme.clone();
        let decoder = decoder.clone();
        rows.push(Row::packed(
            path,
            offset,
            stored,
            size as u64,
            decode(move |bytes, _| {
                let mut out = bytes.to_vec();
                if encrypted_entries {
                    let seed = (master ^ entry_key)
                        .wrapping_add(directory_count)
                        .wrapping_sub(scheme.entry_sub_key);
                    scheme.decrypt_entry(&mut out, &decoder, md5, seed)?;
                }
                Ok(out)
            }),
        ));
    }
    Ok(rows)
}

fn additive_checksum(bytes: &[u8], mut value: u32) -> u32 {
    let (words, tail) = bytes.as_chunks::<4>();
    for word in words {
        value = value.wrapping_add(u32::from_le_bytes(*word));
    }
    for byte in tail {
        value = value.wrapping_add(u32::from(*byte));
    }
    value
}

fn cmvs_md5(input: [u32; 4], variant: &str) -> Result<[u32; 4]> {
    let (mut a, mut b, mut c, mut d): (u32, u32, u32, u32) = match variant {
        "A" | "Chrono" => (0xc74a_2b01, 0xe7c8_ab8f, 0xd8be_dc4e, 0x7302_a4c5),
        "B" => (0x53fe_9b2c, 0xf2c9_3ea8, 0xee81_ba59, 0xa2c8_973e),
        "Memoria" => (0xa794_63f9, 0xb6e7_55c5, 0xc696_af21, 0x6983_e978),
        "Natsu" => (0x63fe_9a7c, 0xc2b9_3e98, 0xef91_ba5c, 0x72c9_a82e),
        "Aoi" => (0xc74a_2b02, 0xe7c8_ab8f, 0x38be_bc4e, 0x7531_a4c3),
        "Mirai" => (0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476),
        _ => anyhow::bail!("CMVS CPZ5 MD5 variant"),
    };
    let initial = [a, b, c, d];
    let mut words = [0u32; 16];
    words[..4].copy_from_slice(&input);
    words[4] = 0x80;
    words[14] = 0x80;
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76a_a478,
        0xe8c7_b756,
        0x2420_70db,
        0xc1bd_ceee,
        0xf57c_0faf,
        0x4787_c62a,
        0xa830_4613,
        0xfd46_9501,
        0x6980_98d8,
        0x8b44_f7af,
        0xffff_5bb1,
        0x895c_d7be,
        0x6b90_1122,
        0xfd98_7193,
        0xa679_438e,
        0x49b4_0821,
        0xf61e_2562,
        0xc040_b340,
        0x265e_5a51,
        0xe9b6_c7aa,
        0xd62f_105d,
        0x0244_1453,
        0xd8a1_e681,
        0xe7d3_fbc8,
        0x21e1_cde6,
        0xc337_07d6,
        0xf4d5_0d87,
        0x455a_14ed,
        0xa9e3_e905,
        0xfcef_a3f8,
        0x676f_02d9,
        0x8d2a_4c8a,
        0xfffa_3942,
        0x8771_f681,
        0x6d9d_6122,
        0xfde5_380c,
        0xa4be_ea44,
        0x4bde_cfa9,
        0xf6bb_4b60,
        0xbebf_bc70,
        0x289b_7ec6,
        0xeaa1_27fa,
        0xd4ef_3085,
        0x0488_1d05,
        0xd9d4_d039,
        0xe6db_99e5,
        0x1fa2_7cf8,
        0xc4ac_5665,
        0xf429_2244,
        0x432a_ff97,
        0xab94_23a7,
        0xfc93_a039,
        0x655b_59c3,
        0x8f0c_cc92,
        0xffef_f47d,
        0x8584_5dd1,
        0x6fa8_7e4f,
        0xfe2c_e6e0,
        0xa301_4314,
        0x4e08_11a1,
        0xf753_7e82,
        0xbd3a_f235,
        0x2ad7_d2bb,
        0xeb86_d391,
    ];
    for i in 0..64 {
        let (f, g) = if i < 16 {
            ((b & c) | (!b & d), i)
        } else if i < 32 {
            ((d & b) | (!d & c), (5 * i + 1) % 16)
        } else if i < 48 {
            (b ^ c ^ d, (3 * i + 5) % 16)
        } else {
            (c ^ (b | !d), (7 * i) % 16)
        };
        let next = a
            .wrapping_add(f)
            .wrapping_add(K[i])
            .wrapping_add(words[g])
            .rotate_left(S[i])
            .wrapping_add(b);
        a = d;
        d = c;
        c = b;
        b = next;
    }
    a = a.wrapping_add(initial[0]);
    b = b.wrapping_add(initial[1]);
    c = c.wrapping_add(initial[2]);
    d = d.wrapping_add(initial[3]);
    Ok(match variant {
        "A" => [d, b, c, a],
        "Chrono" => [
            c ^ 0x45a7_6c2f,
            b.wrapping_sub(0x5ba1_7fcb),
            a ^ 0x79ab_e8ad,
            d.wrapping_sub(0x1c08_561b),
        ],
        "B" => [
            b ^ 0x4987_5325,
            c.wrapping_add(0x54f4_6d7d),
            d ^ 0xad79_48b7,
            a.wrapping_add(0x1d06_38ad),
        ],
        "Memoria" => [b, c, d, a],
        "Natsu" => [
            b.wrapping_add(0x4587_6329),
            c ^ 0x54f3_6d6c,
            d.wrapping_add(0x4387_a749),
            a ^ 0xe3f9_a742,
        ],
        "Aoi" => [
            c ^ 0x53a7_6d2e,
            b.wrapping_add(0x5bb1_7fda),
            a.wrapping_add(0x6853_e14d),
            d ^ 0xf5c6_a9a3,
        ],
        _ => [a, b, c, d],
    })
}

struct Decoder {
    table: [u8; 256],
    scheme: Arc<Scheme>,
}

impl Decoder {
    fn new(scheme: &Scheme, key: u32, summand: u32) -> Self {
        let mut out = Self {
            table: std::array::from_fn(|index| index as u8),
            scheme: Arc::new(scheme.clone()),
        };
        out.initialize(key, summand);
        out
    }
    fn initialize(&mut self, mut key: u32, summand: u32) {
        self.table = std::array::from_fn(|index| index as u8);
        for _ in 0..256 {
            self.table
                .swap(((key >> 16) & 0xff) as usize, (key & 0xff) as usize);
            self.table
                .swap(((key >> 8) & 0xff) as usize, (key >> 24) as usize);
            key =
                summand.wrapping_add(self.scheme.decoder_factor.wrapping_mul(key.rotate_right(2)));
        }
    }
    fn decode(&self, data: &mut [u8], xor: u8) {
        for byte in data {
            *byte = self.table[(xor ^ *byte) as usize];
        }
    }
}

impl Scheme {
    fn decrypt_index_stage_1(&self, data: &mut [u8], key: u32) {
        let secret = self.secret.map(|value| value.wrapping_sub(key));
        let shift = (((key >> 24) ^ (key >> 16) ^ (key >> 8) ^ key ^ 0x0b) & 0x0f) + 7;
        let mut secret_index = 5usize;
        let words = data.len() / 4;
        for index in 0..words {
            let offset = index * 4;
            let encrypted = u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap());
            let decoded = (secret[secret_index] ^ encrypted)
                .wrapping_add(self.index_addend)
                .rotate_right(shift)
                .wrapping_add(0x0101_0101);
            data[offset..offset + 4].copy_from_slice(&decoded.to_le_bytes());
            secret_index = (secret_index + 1) % secret.len();
        }
        let remainder = data.len() - words * 4;
        for (index, byte) in data[words * 4..].iter_mut().enumerate() {
            let shift = u32::try_from((remainder - index) * 4).unwrap();
            *byte =
                (*byte ^ (secret[secret_index] >> shift) as u8).wrapping_sub(self.index_subtrahend);
            secret_index = (secret_index + 1) % secret.len();
        }
    }
    fn decrypt_directory(&self, data: &mut [u8], key: [u32; 4], archive_key: u32) {
        let mut seed = 0x7654_8aefu32;
        let words = data.len() / 4;
        for index in 0..words {
            let offset = index * 4;
            let encrypted = u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap());
            let decoded = (encrypted ^ key[index & 3])
                .wrapping_sub(0x4a91_c262)
                .rotate_left(3)
                .wrapping_sub(seed);
            data[offset..offset + 4].copy_from_slice(&decoded.to_le_bytes());
            seed = seed.wrapping_add(0x10fb_562a ^ archive_key);
        }
        for (index, byte) in data[words * 4..].iter_mut().enumerate() {
            *byte = (*byte ^ (key[(words + index) & 3] >> 6) as u8).wrapping_add(0x37);
        }
    }
    fn decrypt_entries(&self, data: &mut [u8], key: [u32; 4], archive_key: u32) {
        let mut seed = self.index_seed;
        let words = data.len() / 4;
        for index in 0..words {
            let offset = index * 4;
            let encrypted = u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap());
            let decoded = (encrypted ^ key[index & 3])
                .wrapping_sub(seed)
                .rotate_left(2)
                .wrapping_add(0x37a1_9e8b);
            data[offset..offset + 4].copy_from_slice(&decoded.to_le_bytes());
            seed = seed.wrapping_sub(0x0139_fa9b ^ archive_key);
        }
        for (index, byte) in data[words * 4..].iter_mut().enumerate() {
            *byte = (*byte ^ (key[(words + index) & 3] >> 4) as u8).wrapping_add(5);
        }
    }
    fn decrypt_entry(
        &self,
        data: &mut [u8],
        decoder: &Decoder,
        md5: [u32; 4],
        seed: u32,
    ) -> Result<()> {
        let mut secret_bytes = Vec::with_capacity(64);
        for word in self.secret.iter().take(16) {
            secret_bytes.extend_from_slice(&word.to_le_bytes());
        }
        let key = md5[1] >> 2;
        for byte in &mut secret_bytes {
            *byte = (key as u8) ^ decoder.table[*byte as usize];
        }
        let mut secret = [0u32; 16];
        for (index, slot) in secret.iter_mut().enumerate() {
            *slot = u32::from_le_bytes(secret_bytes[index * 4..index * 4 + 4].try_into().unwrap())
                ^ seed;
        }
        let mut rolling = self.entry_init_key;
        let mut secret_index = usize::from(self.entry_key_pos & 15);
        let (words, tail) = data.as_chunks_mut::<4>();
        for chunk in words {
            let encrypted = u32::from_le_bytes(*chunk);
            let decoded = md5[(rolling & 3) as usize]
                ^ ((encrypted
                    ^ secret[((rolling >> 6) & 15) as usize]
                    ^ (secret[secret_index] >> 1))
                    .wrapping_sub(seed));
            *chunk = decoded.to_le_bytes();
            rolling = rolling.wrapping_add(seed).wrapping_add(decoded);
            secret_index = (secret_index + 1) & 15;
        }
        for byte in tail {
            *byte = decoder.table[(*byte ^ self.entry_tail_key) as usize];
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{additive_checksum, cmvs_md5};

    #[test]
    fn additive_checksum_matches_the_native_word_sum() {
        let mut data = Vec::new();
        data.extend_from_slice(&1u32.to_le_bytes());
        data.extend_from_slice(&2u32.to_le_bytes());
        data.push(3);
        assert_eq!(additive_checksum(&data, 4), 10);
    }

    #[test]
    fn mirai_variant_matches_standard_md5_for_sixteen_zero_bytes() {
        assert_eq!(
            cmvs_md5([0; 4], "Mirai").unwrap(),
            [0x3613_e74a, 0xbff9_4be4, 0x2e75_d279, 0xa518_4823]
        );
    }

    #[test]
    fn unknown_variant_is_rejected() {
        assert!(cmvs_md5([0; 4], "unknown").is_err());
    }
}
