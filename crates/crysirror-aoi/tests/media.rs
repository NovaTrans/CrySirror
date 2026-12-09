//! Synthetic image and audio fixtures for the media layer.
//!
//! Every byte is built here: no game data enters the repository. The retail
//! half of `test_load_image_decodes_iph_to_surface` is gated on
//! `AOI_CENSUS_GAME` and only reads the directory it names.

use crysirror_aoi::archive::mount_archives;
use crysirror_aoi::census::require_game_dir;
use crysirror_aoi::media::{AudioCodec, load_image, open_audio};
use crysirror_core::state::ClientId;
use crysirror_resource::DecodeContext;

const CLIENT: ClientId = ClientId(1);

fn context() -> DecodeContext {
    DecodeContext::new(CLIENT)
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

/// Minimal uncompressed IPH: `RIFF` + `IPH\0` magic, the `bmp ` subtype marker
/// at `0x38`, width/height at `0x40`, 16-bit Bgr555 rows from `0x58`.
fn iph_body(width: u16, height: u16, pixels: &[u16]) -> Vec<u8> {
    let mut out = vec![0u8; 0x58];
    out[..4].copy_from_slice(b"RIFF");
    out[8..12].copy_from_slice(b"IPH\0");
    out[0x38..0x3c].copy_from_slice(b"bmp ");
    out[0x40..0x42].copy_from_slice(&width.to_le_bytes());
    out[0x42..0x44].copy_from_slice(&height.to_le_bytes());
    out[0x50..0x52].copy_from_slice(&16u16.to_le_bytes());
    for pixel in pixels {
        out.extend_from_slice(&pixel.to_le_bytes());
    }
    out
}

#[test]
fn test_load_image_decodes_iph_to_surface() {
    // Bgr555 literals: red, green, blue, white.
    let pixels = [0x7c00u16, 0x03e0, 0x001f, 0x7fff];
    let surface =
        load_image("synth.iph", &iph_body(2, 2, &pixels)).expect("decode the synthetic IPH");
    assert_eq!((surface.width, surface.height), (2, 2));
    assert_eq!(surface.rgba.len(), 2 * 2 * 4);
    assert_eq!(&surface.rgba[0..4], &[248, 0, 0, 255]);
    assert_eq!(&surface.rgba[4..8], &[0, 248, 0, 255]);
    assert_eq!(&surface.rgba[8..12], &[0, 0, 248, 255]);
    assert_eq!(&surface.rgba[12..16], &[248, 248, 248, 255]);

    let dir = match require_game_dir(std::env::var_os("AOI_CENSUS_GAME")) {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("{error}: skipping the retail-directory half");
            return;
        }
    };
    let mount = mount_archives(&dir, CLIENT).expect("mount the retail copy");
    let bytes = mount.read("ta06a00.iph").expect("read a retail IPH");
    let surface = load_image("ta06a00.iph", &bytes).expect("decode a retail IPH");
    eprintln!(
        "aoi media: ta06a00.iph {}x{} from {} bytes",
        surface.width,
        surface.height,
        bytes.len()
    );
    assert!(surface.width > 0 && surface.height > 0);
    assert_eq!(
        surface.rgba.len(),
        usize::try_from(surface.width * surface.height).expect("bounded surface") * 4
    );
    let first = &surface.rgba[..4];
    assert!(
        surface.rgba.chunks_exact(4).any(|pixel| pixel != first),
        "decoded surface is blank"
    );
}

/// `AGF\0` fixture: one literal run (command 1) followed by one repeat
/// (command 2). The retail copy ships no `.agf` file, so this is the only place
/// the AGF dispatch is exercised.
#[test]
fn test_load_image_decodes_agf_fixture() {
    let mut commands = Vec::new();
    put_u32(&mut commands, 1 | (2 << 8));
    put_u32(&mut commands, 0xff112233);
    put_u32(&mut commands, 0xff445566);
    put_u32(&mut commands, 2 | (1 << 8));
    put_u32(&mut commands, 0xff778899);

    let mut body = Vec::new();
    body.extend_from_slice(b"AGF\0");
    put_u32(&mut body, 1);
    put_u32(&mut body, 0);
    put_u32(&mut body, 36);
    body.extend_from_slice(&[0u8; 12]);
    put_u32(&mut body, 3);
    put_u32(&mut body, 1);
    body.extend_from_slice(&commands);
    let len = body.len() as u32;
    body[8..12].copy_from_slice(&len.to_le_bytes());

    let surface = load_image("synth.agf", &body).expect("decode the synthetic AGF");
    assert_eq!((surface.width, surface.height), (3, 1));
    assert_eq!(&surface.rgba[0..4], &[0x11, 0x22, 0x33, 0xff]);
    assert_eq!(&surface.rgba[4..8], &[0x44, 0x55, 0x66, 0xff]);
    assert_eq!(&surface.rgba[8..12], &[0x77, 0x88, 0x99, 0xff]);
}

#[test]
fn test_unknown_iph_subtype_fails_visibly() {
    let mut body = iph_body(2, 2, &[0x7fff; 4]);
    body[0x38..0x3c].copy_from_slice(b"zzz\0");
    let error = load_image("broken.iph", &body).expect_err("an IPH without the marker is rejected");
    let text = format!("{error}");
    assert!(text.contains("broken.iph"), "{text}");
    assert!(text.contains("unknown IPH subtype"), "{text}");

    // The marker can be present while the pixel sub-format is not: the shared
    // decoder refuses the depth instead of returning a partial surface.
    let mut body = iph_body(2, 2, &[0x7fff; 4]);
    body[0x50..0x52].copy_from_slice(&24u16.to_le_bytes());
    let error = load_image("deep.iph", &body).expect_err("only 16-bit IPH decodes here");
    let text = format!("{error:#}");
    assert!(text.contains("deep.iph"), "{text}");
    assert!(text.contains("unsupported IPH bit depth"), "{text}");
}

#[test]
fn test_open_audio_strips_aog_header_via_shared_decoder() {
    let mut body = Vec::new();
    body.extend_from_slice(b"AoiOgg\0\0");
    body.resize(44, 0);
    body.extend_from_slice(b"OggS");
    body.extend_from_slice(&[0u8; 26]);

    let audio = open_audio(&context(), "AA0001.aog", &body).expect("strip the AoiOgg header");
    assert_eq!(audio.codec, AudioCodec::Vorbis);
    assert!(audio.data.starts_with(b"OggS"), "{:x?}", &audio.data[..8]);
    assert_eq!(audio.data.len(), body.len() - 44);

    // A container that already is final passes through byte for byte.
    let wav = b"RIFF\x24\0\0\0WAVEfmt \x10\0\0\0".to_vec();
    let audio = open_audio(&context(), "se003.wav", &wav).expect("pass a WAVE through");
    assert_eq!(audio.codec, AudioCodec::Pcm);
    assert_eq!(audio.data, wav);

    let ogg = b"OggS\0\x02\0\0".to_vec();
    let audio = open_audio(&context(), "bgm.ogg", &ogg).expect("pass an Ogg through");
    assert_eq!(audio.codec, AudioCodec::Vorbis);
    assert_eq!(audio.data, ogg);

    let error =
        open_audio(&context(), "raw.dat", b"\x00\x01\x02\x03").expect_err("unknown container");
    assert!(format!("{error}").contains("raw.dat"), "{error}");
}
