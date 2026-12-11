//! `.tad` container decode. Fixtures are synthesised here from shared PNG
//! encoding; no installed game file enters the repository.
use crysirror_image::{ImageSurface, encode_png};
use crysirror_pasture::image::decode_tad;

fn surface(width: u32, height: u32, seed: u8) -> ImageSurface {
    let rgba = (0..width * height)
        .flat_map(|step| {
            let step = u8::try_from(step).unwrap();
            [
                seed.wrapping_add(step * 7),
                seed.wrapping_add(step * 13),
                seed ^ 0x5a,
                255,
            ]
        })
        .collect();
    ImageSurface {
        width,
        height,
        rgba,
    }
}

fn png(width: u32, height: u32, seed: u8) -> Vec<u8> {
    encode_png(&surface(width, height, seed)).unwrap()
}

/// Assemble a container the way the native writer does: every decimal is
/// followed by the ` q` marker, then the PNG streams follow back to back.
fn tad(segments: &[Vec<u8>]) -> Vec<u8> {
    let mut out = segments.len().to_string().into_bytes();
    out.extend_from_slice(b" q");
    for segment in segments {
        out.extend_from_slice(segment.len().to_string().as_bytes());
        out.extend_from_slice(b" q");
    }
    for segment in segments {
        out.extend_from_slice(segment);
    }
    out
}

#[test]
fn test_tad_decodes_all_png_segments() {
    let expected = [surface(2, 2, 3), surface(2, 2, 8), surface(2, 2, 21)];
    let bytes = tad(&[png(2, 2, 3), png(2, 2, 8), png(2, 2, 21)]);
    let atlas = decode_tad(&bytes).unwrap();
    assert_eq!(atlas.segments.len(), 3);
    for (decoded, source) in atlas.segments.iter().zip(&expected) {
        assert_eq!((decoded.width, decoded.height), (2, 2));
        assert_eq!(decoded.rgba, source.rgba);
        assert_eq!(
            decoded.width as usize * decoded.height as usize * 4,
            decoded.rgba.len()
        );
    }
}

#[test]
fn test_tad_rejects_header_length_mismatch() {
    let mut bytes = tad(&[png(2, 2, 1), png(2, 2, 2)]);
    bytes.push(0);
    let error = decode_tad(&bytes).unwrap_err().to_string();
    assert!(error.contains("tad length mismatch"), "{error}");
    assert!(error.contains("file is"), "{error}");
}

#[test]
fn test_tad_rejects_non_png_segment() {
    let bytes = tad(&[png(2, 2, 4), vec![0xa5; 64]]);
    let error = decode_tad(&bytes).unwrap_err().to_string();
    assert!(error.contains("[SetTex2S] PNG sig mismatch."), "{error}");
    assert!(error.contains("segment 1"), "{error}");
}

#[test]
fn test_tad_rejects_unparsable_header() {
    let truncated = decode_tad(b"2 q5 q").unwrap_err().to_string();
    assert!(
        truncated.contains("[LoadTex2S] Header parse failed (expect ' q' after Num)."),
        "{truncated}"
    );
    assert!(truncated.contains("token 2"), "{truncated}");
    let no_marker = decode_tad(b"2 q5x").unwrap_err().to_string();
    assert!(
        no_marker.contains("[LoadTex2S] Header parse failed (expect ' q' after Num)."),
        "{no_marker}"
    );
    assert!(no_marker.contains("token 1"), "{no_marker}");
}

#[test]
fn test_tad_segment_index_out_of_range_is_named() {
    let atlas = decode_tad(&tad(&[png(2, 2, 5), png(2, 2, 6)])).unwrap();
    assert_eq!(atlas.segment(1).unwrap().rgba.len(), 2 * 2 * 4);
    let error = atlas.segment(2).unwrap_err().to_string();
    assert!(error.contains("[SetTex2S] idx OOR"), "{error}");
    assert!(error.contains("2 of 2"), "{error}");
}

#[test]
fn test_tad_redecode_is_deterministic() {
    let bytes = tad(&[png(4, 3, 11), png(1, 5, 12)]);
    let first = decode_tad(&bytes).unwrap();
    let second = decode_tad(&bytes).unwrap();
    assert_eq!(first, second);
}

/// Reads one installed container read-only. Ignored by default so the leaf run
/// needs no game data; run it with the installation named:
/// `PASTURE_TITLE_DIR=<dir> cargo test --release --test image -- --ignored`.
#[test]
#[ignore = "reads the installed game directory named by PASTURE_TITLE_DIR"]
fn test_tad_real_sample_decodes() {
    let root = std::env::var_os("PASTURE_TITLE_DIR")
        .expect("set PASTURE_TITLE_DIR to the installation to run this check");
    let bytes = std::fs::read(std::path::Path::new(&root).join("pic/bg/1.tad")).unwrap();
    // Take the expected frame size from the PNG's own IHDR rather than
    // restating it, so the check is the container boundary and not a constant.
    let png_at = bytes
        .windows(8)
        .position(|window| window == b"\x89PNG\r\n\x1a\n")
        .unwrap();
    let ihdr = &bytes[png_at + 16..png_at + 24];
    let width = u32::from_be_bytes(ihdr[..4].try_into().unwrap());
    let height = u32::from_be_bytes(ihdr[4..].try_into().unwrap());
    let atlas = decode_tad(&bytes).unwrap();
    assert_eq!(atlas.segments.len(), 1);
    let segment = &atlas.segments[0];
    assert_eq!((segment.width, segment.height), (width, height));
    assert_eq!(segment.rgba.len() as u32, width * height * 4);
}
