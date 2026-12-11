// SPDX-License-Identifier: MPL-2.0
use crysirror_text::font_face::{FontFace, GlyphRaster};
use std::sync::Arc;

#[test]
#[ignore = "requires a licensed system font path: CRYSIRROR_TEST_FONT"]
fn supplied_face_metrics_kerning_and_bitmaps() {
    let path = std::env::var_os("CRYSIRROR_TEST_FONT").expect("CRYSIRROR_TEST_FONT");
    let face = FontFace::parse(Arc::new(std::fs::read(path).unwrap()), 0, 48).unwrap();
    let m = face.metrics();
    assert!(!m.family.is_empty() && m.point_size == 48, "{m:?}");
    assert!(m.ascent > m.cap_height && m.cap_height > m.x_height && m.x_height > 0. && m.descent < 0., "{m:?}");
    assert!(m.line_height >= m.ascent - m.descent, "{m:?}");
    let a = face.glyph_index('A' as u32).unwrap();
    let g = face.glyph_metrics(a).unwrap();
    assert!(g.width > 10. && g.height > 20. && g.advance > g.width * 0.8 && (g.bearing_y - m.cap_height).abs() < 2., "{g:?}");
    let (w, h, smooth) = face.render(a, 4, GlyphRaster::Smooth).unwrap();
    assert_eq!((w, h), (g.width as u32 + 8, g.height as u32 + 8));
    assert!(smooth.iter().any(|&p| p == 255) && smooth[0] == 0);
    let (_, _, sdf) = face.render(a, 4, GlyphRaster::Distance { spread: 4, oversample: 1 }).unwrap();
    assert!(sdf[0] < 64 && sdf.iter().any(|&p| p > 192));
    // Doubling the size doubles the advance.
    let mut big = face.clone();
    big.set_point_size(96).unwrap();
    assert!((big.glyph_metrics(a).unwrap().advance - 2. * g.advance).abs() < 0.01);
    let v = face.glyph_index('V' as u32).unwrap();
    if let Some(k) = face.pair_adjustment(a, v) {
        assert!(k.first[2] < 0., "AV kerns tighter: {k:?}");
    }
}
