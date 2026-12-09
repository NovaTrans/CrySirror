// SPDX-License-Identifier: MIT
//! Synthetic BSG/GSA fixtures built byte by byte. No game data is stored in
//! the repository; every frame in these tests is generated here.
use crysirror_bishop::archive::composition_parts;
use crysirror_bishop::image::{
    BsgDecoder, GsaDecoder, decode_bsg, decode_gsa, register_decoders,
};
use crysirror_image::{DecoderRegistry, ImageDecoder};

const WIDTH: usize = 5;
const HEIGHT: usize = 3;

/// One top-left pixel used by every BSG expectation. Rows are stored bottom-up
/// in the fixture, so a wrong row order changes the decoded surface.
fn bsg_pixel(x: usize, y: usize) -> [u8; 4] {
    [
        (x * 37 + y * 11) as u8,
        (x * 5 + y * 29) as u8,
        (x * 13 + y * 7) as u8,
        (x * 19 + y * 3) as u8,
    ]
}

fn bsg_index(x: usize, y: usize) -> u8 {
    ((x * 29 + y * 17) % 251) as u8
}

fn bsg_palette() -> Vec<u8> {
    let mut palette = vec![0u8; 256 * 4];
    for index in 0..256usize {
        palette[index * 4] = index as u8;
        palette[index * 4 + 1] = 255 - index as u8;
        palette[index * 4 + 2] = (index * 7 % 251) as u8;
    }
    palette
}

/// Bottom-up stored memory of one BSG frame in its native stride.
fn bsg_memory(width: usize, height: usize, color: u8) -> Vec<u8> {
    let stride = if color == 2 { 1 } else { 4 };
    let mut memory = vec![0u8; width * height * stride];
    for row in 0..height {
        let y = height - 1 - row;
        for x in 0..width {
            let pixel = bsg_pixel(x, y);
            let at = (row * width + x) * stride;
            match color {
                0 => {
                    memory[at] = pixel[2];
                    memory[at + 1] = pixel[1];
                    memory[at + 2] = pixel[0];
                    memory[at + 3] = pixel[3];
                }
                1 => {
                    memory[at] = pixel[2];
                    memory[at + 1] = pixel[1];
                    memory[at + 2] = pixel[0];
                }
                _ => memory[at] = bsg_index(x, y),
            }
        }
    }
    memory
}

fn bsg_expected(width: usize, height: usize, color: u8, palette: Option<&[u8]>) -> Vec<u8> {
    let mut rgba = vec![0u8; width * height * 4];
    for y in 0..height {
        for x in 0..width {
            let at = (y * width + x) * 4;
            let pixel = bsg_pixel(x, y);
            match color {
                0 => rgba[at..at + 4].copy_from_slice(&pixel),
                1 => {
                    rgba[at..at + 3].copy_from_slice(&pixel[..3]);
                    rgba[at + 3] = 0xFF;
                }
                _ => {
                    let index = bsg_index(x, y);
                    if let Some(palette) = palette {
                        let entry = usize::from(index) * 4;
                        rgba[at] = palette[entry + 2];
                        rgba[at + 1] = palette[entry + 1];
                        rgba[at + 2] = palette[entry];
                    } else {
                        rgba[at..at + 3].fill(index);
                    }
                    rgba[at + 3] = 0xFF;
                }
            }
        }
    }
    rgba
}

fn rle_plane(values: &[u8]) -> Vec<u8> {
    let mut remaining = 0usize;
    let mut body = Vec::new();
    for run in values.chunks(128) {
        body.push((run.len() - 1) as u8);
        body.extend_from_slice(run);
        remaining += 1 + run.len();
    }
    let mut stream = Vec::new();
    stream.extend_from_slice(&(remaining as i32).to_le_bytes());
    stream.extend(body);
    stream
}

/// Literal-only LZ stream: the literal bytes are the plane deltas, escaped
/// when they equal the control byte.
fn lz_plane(values: &[u8]) -> Vec<u8> {
    let control = 0u8;
    let mut body = Vec::new();
    let mut previous = 0u8;
    for &value in values {
        let delta = value.wrapping_sub(previous);
        previous = value;
        if delta == control {
            body.push(control);
            body.push(control);
        } else {
            body.push(delta);
        }
    }
    let mut stream = Vec::new();
    stream.push(control);
    stream.extend_from_slice(&((5 + body.len()) as i32).to_le_bytes());
    stream.extend(body);
    stream
}

fn bsg_file(
    width: usize,
    height: usize,
    color: u8,
    compression: u8,
    unpacked: usize,
    data: &[u8],
    palette: Option<&[u8]>,
) -> Vec<u8> {
    let mut header = vec![0u8; 0x40];
    header[..13].copy_from_slice(b"BSS-Graphics\0");
    header[0x12..0x16].copy_from_slice(&(unpacked as i32).to_le_bytes());
    header[0x16..0x18].copy_from_slice(&(width as u16).to_le_bytes());
    header[0x18..0x1A].copy_from_slice(&(height as u16).to_le_bytes());
    header[0x30] = color;
    header[0x31] = compression;
    header[0x32..0x36].copy_from_slice(&(0x40i32).to_le_bytes());
    header[0x36..0x3A].copy_from_slice(&(data.len() as i32).to_le_bytes());
    let palette_offset = palette.map_or(0, |_| 0x40 + data.len());
    header[0x3A..0x3E].copy_from_slice(&(palette_offset as i32).to_le_bytes());
    let mut file = header;
    file.extend_from_slice(data);
    if let Some(palette) = palette {
        file.extend_from_slice(palette);
    }
    file
}

fn bsg_bytes(
    width: usize,
    height: usize,
    color: u8,
    compression: u8,
    palette: Option<&[u8]>,
) -> Vec<u8> {
    let stride = if color == 2 { 1 } else { 4 };
    let planes = match color {
        0 => 4,
        1 => 3,
        _ => 1,
    };
    let memory = bsg_memory(width, height, color);
    let data = if compression == 0 {
        if color == 1 {
            let mut raw = Vec::with_capacity(width * height * 3);
            for pixel in memory.chunks_exact(4) {
                raw.extend_from_slice(&pixel[..3]);
            }
            raw
        } else {
            memory.clone()
        }
    } else {
        let mut data = Vec::new();
        for plane in 0..planes {
            let values: Vec<u8> = (0..width * height)
                .map(|pixel| memory[plane + pixel * stride])
                .collect();
            data.extend(if compression == 1 {
                rle_plane(&values)
            } else {
                lz_plane(&values)
            });
        }
        data
    };
    bsg_file(
        width,
        height,
        color,
        compression,
        memory.len(),
        &data,
        palette,
    )
}

#[test]
fn bishop_bsg_decodes_all_color_and_compression_modes() {
    let palette = bsg_palette();
    for color in 0..3u8 {
        let palette = if color == 2 { Some(&palette[..]) } else { None };
        for compression in 0..3u8 {
            let bytes = bsg_bytes(WIDTH, HEIGHT, color, compression, palette);
            let surface = decode_bsg(&bytes)
                .unwrap_or_else(|e| panic!("color {color} compression {compression}: {e:#}"));
            assert_eq!([surface.width, surface.height], [WIDTH as u32, HEIGHT as u32]);
            assert_eq!(
                surface.rgba,
                bsg_expected(WIDTH, HEIGHT, color, palette),
                "color {color} compression {compression}"
            );
        }
    }
    // Retail hit masks store no palette; an absent palette maps the index to
    // its own grey level instead of failing.
    let bytes = bsg_bytes(WIDTH, HEIGHT, 2, 0, None);
    let surface = decode_bsg(&bytes).unwrap();
    assert_eq!(surface.rgba, bsg_expected(WIDTH, HEIGHT, 2, None));
}

#[test]
fn bishop_bsg_decode_is_deterministic() {
    let bytes = bsg_bytes(WIDTH, HEIGHT, 1, 2, None);
    let first = decode_bsg(&bytes).unwrap();
    let second = decode_bsg(&bytes).unwrap();
    let third = BsgDecoder.decode(&bytes).unwrap();
    assert_eq!(first, second);
    assert_eq!(first, third);
    assert!(first.validate().is_ok());
}

#[test]
fn bishop_unknown_bsg_mode_fails_visibly() {
    let mut bytes = bsg_bytes(WIDTH, HEIGHT, 0, 0, None);
    bytes[0x30] = 3;
    let error = decode_bsg(&bytes).unwrap_err();
    assert!(
        format!("{error:#}").contains("unsupported BSG color mode 3"),
        "{error:#}"
    );
    let mut bytes = bsg_bytes(WIDTH, HEIGHT, 0, 0, None);
    bytes[0x31] = 3;
    let error = decode_bsg(&bytes).unwrap_err();
    assert!(
        format!("{error:#}").contains("unsupported BSG compression mode 3"),
        "{error:#}"
    );
    let error = decode_bsg(b"BS").unwrap_err();
    assert!(format!("{error:#}").contains("header"), "{error:#}");
    let mut bytes = bsg_bytes(WIDTH, HEIGHT, 0, 1, None);
    bytes.truncate(bytes.len() - 4);
    assert!(
        decode_bsg(&bytes).is_err(),
        "a truncated RLE stream must fail instead of returning a surface"
    );
}

#[test]
fn bishop_bsg_lz_match_before_plane_start_fails() {
    // Plane 0: control 0, declared 8, then an escape match at distance 20
    // bytes, which is before the first pixel of the plane.
    let data = [0u8, 8, 0, 0, 0, 0, 6, 1];
    let file = bsg_file(1, 1, 0, 2, 4, &data, None);
    let error = decode_bsg(&file).unwrap_err();
    assert!(
        format!("{error:#}").contains("before the plane start"),
        "{error:#}"
    );
}

#[test]
fn bishop_bss_composition_splits_into_layer_spans() {
    let first = bsg_bytes(WIDTH, HEIGHT, 0, 0, None);
    let second = bsg_bytes(3, 2, 1, 0, None);
    let mut composition = vec![0u8; 0x20];
    composition[..16].copy_from_slice(b"BSS-Composition\0");
    composition[0x11] = 2;
    composition.extend_from_slice(&first);
    composition.extend_from_slice(&second);
    let parts = composition_parts(&composition).unwrap();
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0], 0x20..0x20 + first.len());
    assert_eq!(parts[1].start, 0x20 + first.len());
    assert_eq!(parts[1].end, composition.len());
    let decoded = decode_bsg(&composition[parts[0].clone()]).unwrap();
    assert_eq!(decoded.rgba, bsg_expected(WIDTH, HEIGHT, 0, None));
    let decoded = decode_bsg(&composition[parts[1].clone()]).unwrap();
    assert_eq!(decoded.rgba, bsg_expected(3, 2, 1, None));
    let error = decode_bsg(&composition).unwrap_err();
    assert!(
        format!("{error:#}").contains("composition_parts"),
        "a layer container is not one frame: {error:#}"
    );
    let mut trailing = composition.clone();
    trailing.push(0);
    assert!(
        composition_parts(&trailing).is_err(),
        "trailing bytes after the last layer must fail"
    );
}

#[test]
fn bishop_bsg_rle_repeat_and_lz_match_reconstruct_planes() {
    // Indexed frame, no palette: the four bytes map to grey levels. Both
    // streams are hand-written because the bulk fixture only emits literals.
    let rle = bsg_file(4, 1, 2, 1, 4, &[4, 0, 0, 0, 0xFE, 7, 0, 9], None);
    let surface = decode_bsg(&rle).unwrap();
    assert_eq!(
        surface.rgba,
        [
            7, 7, 7, 255, 7, 7, 7, 255, 7, 7, 7, 255, 9, 9, 9, 255
        ],
        "RLE repeat run of three then one literal"
    );
    // Control 0, declared 10: deltas 10, 2 then a two-byte match at distance
    // one (offset 2 is decremented because it exceeds the control byte).
    let lz_data = [0u8, 10, 0, 0, 0, 10, 2, 0, 2, 2];
    let lz = bsg_file(4, 1, 2, 2, 4, &lz_data, None);
    let surface = decode_bsg(&lz).unwrap();
    assert_eq!(
        surface.rgba,
        [10u8, 10, 10, 255, 12, 12, 12, 255, 14, 14, 14, 255, 16, 16, 16, 255],
        "LZ literals are deltas and the match copies the previous delta"
    );
}

fn gsa_pixel(x: usize, y: usize) -> [u8; 4] {
    [
        (x * 41 + y * 7) as u8,
        (x * 3 + y * 31) as u8,
        (x * 23 + y * 5) as u8,
        (x * 11 + y * 13) as u8,
    ]
}

struct BitWriter {
    bytes: Vec<u8>,
    bit: usize,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            bit: 0,
        }
    }

    fn put(&mut self, value: u32, count: u32) {
        for bit in 0..count {
            if self.bit % 8 == 0 {
                self.bytes.push(0);
            }
            let index = self.bit / 8;
            self.bytes[index] |= (((value >> bit) & 1) as u8) << (self.bit % 8);
            self.bit += 1;
        }
    }
}

/// Build one GSA frame plus the RGBA surface a correct decode must produce.
/// Every 2x2 block is coded as absolute 8-bit values (code 7), which keeps the
/// fixture independent of the predictor paths.
fn gsa_frame(kind: i32, width: usize, height: usize) -> (Vec<u8>, Vec<u8>) {
    let bgr24 = kind == 3 || kind == 0x83;
    let expand = kind & 0x80 != 0;
    let bpp = if bgr24 { 3 } else { 4 };
    let stride = if bgr24 {
        (width * 3 + 3) & !3
    } else {
        width * 4
    };
    let rows = (height + 1) & !1;
    let mut planes = vec![0u8; stride * rows];
    for row in 0..height {
        let y = height - 1 - row;
        for x in 0..width {
            let pixel = gsa_pixel(x, y);
            let stored = if expand {
                [pixel[2] >> 3, pixel[1] >> 2, pixel[0] >> 2]
            } else {
                [pixel[2], pixel[1], pixel[0]]
            };
            let at = row * stride + x * bpp;
            planes[at..at + 3].copy_from_slice(&stored);
            if !bgr24 {
                planes[at + 3] = pixel[3];
            }
        }
    }
    let mut bits = BitWriter::new();
    let plane_order: &[usize] = if bgr24 { &[0, 1, 2] } else { &[3, 0, 1, 2] };
    for &plane in plane_order {
        let mut y = 0;
        while y < rows {
            let mut x = 0;
            while x < width {
                bits.put(7, 3);
                for (row, column) in [(y, x), (y, x + 1), (y + 1, x), (y + 1, x + 1)] {
                    let value = planes[plane + row * stride + column * bpp];
                    bits.put(u32::from(value), 8);
                }
                x += 2;
            }
            y += 2;
        }
    }
    let mut file = vec![0u8; 0xD8];
    file[..4].copy_from_slice(&[0x8C, 0x8E, 0x42, 0x4D]);
    file[0xC0..0xC4].copy_from_slice(&kind.to_le_bytes());
    file[0xC4..0xC8].copy_from_slice(&(width as u32).to_le_bytes());
    file[0xC8..0xCC].copy_from_slice(&(height as u32).to_le_bytes());
    file.extend_from_slice(&bits.bytes);
    let mut expected = vec![0u8; width * height * 4];
    for y in 0..height {
        for x in 0..width {
            let pixel = gsa_pixel(x, y);
            let at = (y * width + x) * 4;
            if expand {
                expected[at] = (pixel[0] >> 2) << 2;
                expected[at + 1] = (pixel[1] >> 2) << 2;
                expected[at + 2] = (pixel[2] >> 3) << 3;
            } else {
                expected[at] = pixel[0];
                expected[at + 1] = pixel[1];
                expected[at + 2] = pixel[2];
            }
            expected[at + 3] = if bgr24 { 0xFF } else { pixel[3] };
        }
    }
    (file, expected)
}

#[test]
fn bishop_gsa_decodes_bgr24_and_bgra32() {
    for kind in [3i32, 4, 0x83, 0x84] {
        let (file, expected) = gsa_frame(kind, 6, 5);
        let surface = decode_gsa(&file).unwrap_or_else(|e| panic!("kind {kind:#x}: {e:#}"));
        assert_eq!([surface.width, surface.height], [6, 5]);
        assert_eq!(surface.rgba, expected, "kind {kind:#x}");
        let decoder = GsaDecoder.decode(&file).unwrap();
        assert_eq!(decoder, surface);
    }
}

#[test]
fn bishop_gsa_predictor_blocks_follow_the_reference() {
    // 6x2 BGR24: block 0 is absolute, block 1 copies block 0 and block 2 adds
    // the four delta codes to block 1. Only the predictor codes are exercised
    // here; the bulk fixture above uses absolute blocks throughout.
    let planes: [[[u8; 6]; 2]; 3] = [
        [[10, 20, 10, 20, 11, 20], [50, 60, 50, 60, 51, 60]],
        [[11, 21, 11, 21, 12, 21], [51, 61, 51, 61, 52, 61]],
        [[12, 22, 12, 22, 13, 22], [52, 62, 52, 62, 53, 62]],
    ];
    let mut bits = BitWriter::new();
    for plane in planes {
        bits.put(7, 3);
        for value in [plane[0][0], plane[0][1], plane[1][0], plane[1][1]] {
            bits.put(u32::from(value), 8);
        }
        bits.put(0, 3);
        bits.put(1, 3);
        // One-bit deltas: +1, 0, +1, 0 over the copied block.
        for delta in [1u32, 0, 1, 0] {
            bits.put(delta, 1);
        }
    }
    let mut file = vec![0u8; 0xD8];
    file[..4].copy_from_slice(&[0x8C, 0x8E, 0x42, 0x4D]);
    file[0xC0..0xC4].copy_from_slice(&3i32.to_le_bytes());
    file[0xC4..0xC8].copy_from_slice(&6u32.to_le_bytes());
    file[0xC8..0xCC].copy_from_slice(&2u32.to_le_bytes());
    file.extend_from_slice(&bits.bytes);
    let surface = decode_gsa(&file).unwrap();
    let mut expected = vec![0u8; 6 * 2 * 4];
    for y in 0..2usize {
        let stored = 1 - y;
        for x in 0..6usize {
            let at = (y * 6 + x) * 4;
            expected[at] = planes[2][stored][x];
            expected[at + 1] = planes[1][stored][x];
            expected[at + 2] = planes[0][stored][x];
            expected[at + 3] = 0xFF;
        }
    }
    assert_eq!(surface.rgba, expected);
}

#[test]
fn bishop_gsa_rejects_bad_frames() {
    let (file, _) = gsa_frame(3, 4, 4);
    let mut bad = file.clone();
    bad[0] = 0;
    let error = decode_gsa(&bad).unwrap_err();
    assert!(format!("{error:#}").contains("signature"), "{error:#}");
    let truncated = &file[..0xD8];
    let error = decode_gsa(truncated).unwrap_err();
    assert!(
        format!("{error:#}").contains("bit stream is truncated"),
        "{error:#}"
    );
    let mut odd = file;
    odd[0xC4..0xC8].copy_from_slice(&5u32.to_le_bytes());
    let error = decode_gsa(&odd).unwrap_err();
    assert!(format!("{error:#}").contains("2x2 block"), "{error:#}");
}

#[test]
fn bishop_register_decoders_registers_bishop_extensions() {
    let mut registry = DecoderRegistry::default();
    register_decoders(&mut registry).unwrap();
    let bsg = bsg_bytes(2, 2, 0, 0, None);
    let surface = registry.decode("frame.bsg", &bsg).unwrap();
    assert_eq!([surface.width, surface.height], [2, 2]);
    let (gsa, expected) = gsa_frame(3, 4, 2);
    for name in ["part.gsa", "part.g07", "part.g12", "part.gs3", "part.gs9"] {
        let surface = registry.decode(name, &gsa).unwrap();
        assert_eq!(surface.rgba, expected, "{name}");
    }
    let error = register_decoders(&mut registry).unwrap_err();
    assert!(
        format!("{error:#}").contains("duplicate image decoder"),
        "{error:#}"
    );
}
