// SPDX-License-Identifier: MPL-2.0
//! `__cs('ctx', op, canvas, ...)`: the canvas 2D context of the browser layer
//! over the shared [`crysirror_image::canvas2d`] raster. The script keeps the
//! readable context attributes and sends the drawing state before an
//! operation when it changed; text is laid out from host glyphs here.
use crate::host::{Bridge, err, num, s, with};
use anyhow::Result;
use boa_engine::object::builtins::{JsArray, JsArrayBuffer};
use boa_engine::{Context, JsNativeError, JsResult, JsValue};
use crysirror_image::canvas2d::{Canvas2d, Cap, Composite, Join, PatternSource, Source, Style};

fn arr(v: Option<&JsValue>, ctx: &mut Context) -> JsResult<Option<Vec<JsValue>>> {
    let Some(o) = v.and_then(|v| v.as_object()).cloned() else { return Ok(None) };
    let Ok(a) = JsArray::from_object(o) else { return Ok(None) };
    let n = a.length(ctx)?;
    let mut out = Vec::with_capacity(n as usize);
    for i in 0..n {
        out.push(a.get(i, ctx)?);
    }
    Ok(Some(out))
}
fn f(v: &[JsValue], i: usize) -> f32 {
    num(v, i) as f32
}
fn stops(v: Option<&JsValue>, ctx: &mut Context) -> JsResult<Vec<(f32, [u8; 4])>> {
    let mut out = Vec::new();
    if let Some(list) = arr(v, ctx)? {
        for pair in list.chunks_exact(2) {
            let t = pair[0].to_number(ctx)? as f32;
            let c = pair[1].to_string(ctx)?.to_std_string_escaped();
            if let Some(c) = crysirror_image::css_color::parse(&c) {
                out.push((t, c));
            }
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(out)
}

/// A style from the script: a CSS colour string, or
/// `['linear', x0, y0, x1, y1, stops]`, `['radial', x0, y0, r0, x1, y1, r1, stops]`,
/// `['pattern', kind, id, repetition, a, b, c, d, e, f]`. Pattern sources
/// are resolved against the bridge afterwards.
enum StyleArg {
    Ready(Style),
    Pattern { kind: f64, id: u32, repeat: (bool, bool), m: [f32; 6] },
}
fn style(v: Option<&JsValue>, ctx: &mut Context) -> JsResult<Option<StyleArg>> {
    let Some(v) = v else { return Ok(None) };
    if let Some(list) = arr(Some(v), ctx)? {
        let kind = list.first().map(|k| k.display().to_string()).unwrap_or_default();
        return Ok(match kind.trim_matches('"') {
            "linear" => Some(StyleArg::Ready(Style::Linear { from: [f(&list, 1), f(&list, 2)], to: [f(&list, 3), f(&list, 4)], stops: stops(list.get(5), ctx)? })),
            "radial" => Some(StyleArg::Ready(Style::Radial { c0: [f(&list, 1), f(&list, 2)], r0: f(&list, 3), c1: [f(&list, 4), f(&list, 5)], r1: f(&list, 6), stops: stops(list.get(7), ctx)? })),
            "pattern" => {
                let rep = list.get(3).map(|r| r.display().to_string()).unwrap_or_default();
                let repeat = match rep.trim_matches('"') {
                    "repeat-x" => (true, false),
                    "repeat-y" => (false, true),
                    "no-repeat" => (false, false),
                    _ => (true, true),
                };
                let m = if list.len() >= 10 { [f(&list, 4), f(&list, 5), f(&list, 6), f(&list, 7), f(&list, 8), f(&list, 9)] } else { [1., 0., 0., 1., 0., 0.] };
                Some(StyleArg::Pattern { kind: num(&list, 1), id: num(&list, 2) as u32, repeat, m })
            }
            _ => None,
        });
    }
    let text = v.to_string(ctx)?.to_std_string_escaped();
    Ok(crysirror_image::css_color::parse(&text).map(|c| StyleArg::Ready(Style::Color(c))))
}
impl StyleArg {
    fn resolve(self, b: &Bridge) -> Option<Style> {
        match self {
            StyleArg::Ready(s) => Some(s),
            StyleArg::Pattern { kind, id, repeat, m } => {
                b.source(kind, id).map(|source| Style::Pattern { source: PatternSource(source), repeat_x: repeat.0, repeat_y: repeat.1, transform: m })
            }
        }
    }
}

fn canvas<R>(id: u32, f: impl FnOnce(&mut Canvas2d) -> R) -> JsResult<Option<R>> {
    with(|b| Ok(b.canvases.get_mut(&id).map(f))).map_err(err)
}

pub fn op(a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let sub = s(a, 0, ctx)?;
    let id = num(a, 1) as u32;
    let a = &a[2.min(a.len())..];
    let undef = Ok(JsValue::undefined());
    match sub.as_str() {
        "state" => {
            // fill, stroke, alpha, composite, lineWidth, cap, join, miter, dash,
            // dashOffset, smoothing, shadowColor, shadowBlur, shadowX, shadowY, a..f
            let (fill, stroke) = (style(a.first(), ctx)?, style(a.get(1), ctx)?);
            let (fill, stroke) = with(|b| Ok((fill.and_then(|v| v.resolve(b)), stroke.and_then(|v| v.resolve(b))))).map_err(err)?;
            let comp = s(a, 3, ctx)?;
            let cap = s(a, 5, ctx)?;
            let join = s(a, 6, ctx)?;
            let dash: Vec<f32> = arr(a.get(8), ctx)?.unwrap_or_default().iter().filter_map(|v| v.as_number()).map(|v| v as f32).collect();
            let shadow = crysirror_image::css_color::parse(&s(a, 11, ctx)?).unwrap_or([0; 4]);
            canvas(id, |c| {
                let st = &mut c.state;
                if let Some(v) = fill {
                    st.fill = v;
                }
                if let Some(v) = stroke {
                    st.stroke = v;
                }
                st.alpha = f(a, 2).clamp(0., 1.);
                if let Some(c) = Composite::parse(&comp) {
                    st.composite = c;
                }
                st.line_width = f(a, 4);
                st.cap = match cap.as_str() {
                    "round" => Cap::Round,
                    "square" => Cap::Square,
                    _ => Cap::Butt,
                };
                st.join = match join.as_str() {
                    "round" => Join::Round,
                    "bevel" => Join::Bevel,
                    _ => Join::Miter,
                };
                st.miter_limit = f(a, 7);
                st.dash = if dash.iter().all(|v| v.is_finite() && *v >= 0.) && dash.iter().any(|v| *v > 0.) { if dash.len() % 2 == 1 { [dash.clone(), dash].concat() } else { dash } } else { Vec::new() };
                st.dash_offset = f(a, 9);
                st.smoothing = a.get(10).is_none_or(|v| v.to_boolean());
                st.shadow_color = shadow;
                st.shadow_blur = f(a, 12).max(0.);
                st.shadow_offset = [f(a, 13), f(a, 14)];
                let m = [f(a, 15), f(a, 16), f(a, 17), f(a, 18), f(a, 19), f(a, 20)];
                if m.iter().all(|v| v.is_finite()) {
                    st.transform = m;
                }
            })?;
            undef
        }
        "save" => canvas(id, Canvas2d::save).map(|_| JsValue::undefined()),
        "restore" => canvas(id, Canvas2d::restore).map(|_| JsValue::undefined()),
        "begin" => canvas(id, Canvas2d::begin_path).map(|_| JsValue::undefined()),
        "close" => canvas(id, Canvas2d::close_path).map(|_| JsValue::undefined()),
        "move" => canvas(id, |c| c.move_to(f(a, 0), f(a, 1))).map(|_| JsValue::undefined()),
        "line" => canvas(id, |c| c.line_to(f(a, 0), f(a, 1))).map(|_| JsValue::undefined()),
        "quad" => canvas(id, |c| c.quad_to(f(a, 0), f(a, 1), f(a, 2), f(a, 3))).map(|_| JsValue::undefined()),
        "cubic" => canvas(id, |c| c.cubic_to(f(a, 0), f(a, 1), f(a, 2), f(a, 3), f(a, 4), f(a, 5))).map(|_| JsValue::undefined()),
        "arc" => canvas(id, |c| c.arc(f(a, 0), f(a, 1), f(a, 2), f(a, 3), f(a, 4), a.get(5).is_some_and(|v| v.to_boolean()))).map(|_| JsValue::undefined()),
        "arcTo" => canvas(id, |c| c.arc_to(f(a, 0), f(a, 1), f(a, 2), f(a, 3), f(a, 4))).map(|_| JsValue::undefined()),
        "ellipse" => canvas(id, |c| c.ellipse(f(a, 0), f(a, 1), f(a, 2), f(a, 3), f(a, 4), f(a, 5), f(a, 6), a.get(7).is_some_and(|v| v.to_boolean()))).map(|_| JsValue::undefined()),
        "rect" => canvas(id, |c| c.rect(f(a, 0), f(a, 1), f(a, 2), f(a, 3))).map(|_| JsValue::undefined()),
        "roundRect" => canvas(id, |c| c.round_rect(f(a, 0), f(a, 1), f(a, 2), f(a, 3), [f(a, 4), f(a, 5), f(a, 6), f(a, 7)])).map(|_| JsValue::undefined()),
        "fill" => canvas(id, |c| c.fill(a.first().is_some_and(|v| v.to_boolean()))).map(|_| JsValue::undefined()),
        "stroke" => canvas(id, Canvas2d::stroke).map(|_| JsValue::undefined()),
        "clip" => canvas(id, |c| c.clip(a.first().is_some_and(|v| v.to_boolean()))).map(|_| JsValue::undefined()),
        "inPath" => Ok(canvas(id, |c| c.is_point_in_path(f(a, 0), f(a, 1), a.get(2).is_some_and(|v| v.to_boolean())))?.unwrap_or(false).into()),
        "fillRect" => canvas(id, |c| c.fill_rect(f(a, 0), f(a, 1), f(a, 2), f(a, 3))).map(|_| JsValue::undefined()),
        "strokeRect" => canvas(id, |c| c.stroke_rect(f(a, 0), f(a, 1), f(a, 2), f(a, 3))).map(|_| JsValue::undefined()),
        "clearRect" => canvas(id, |c| c.clear_rect(f(a, 0), f(a, 1), f(a, 2), f(a, 3))).map(|_| JsValue::undefined()),
        "drawImage" => {
            // kind, srcId, sx, sy, sw, sh, dx, dy, dw, dh
            with(|b| {
                let Some(src) = b.source(num(a, 0), num(a, 1) as u32) else { return Ok(()) };
                if let Some(c) = b.canvases.get_mut(&id) {
                    c.draw_image(&src, [f(a, 2), f(a, 3), f(a, 4), f(a, 5)], [f(a, 6), f(a, 7), f(a, 8), f(a, 9)]);
                }
                Ok(())
            })
            .map_err(err)?;
            undef
        }
        "text" => {
            // text, x, y, family, size, align, baseline, maxWidth, stroke
            let text = s(a, 0, ctx)?;
            let family = s(a, 3, ctx)?;
            let align = s(a, 5, ctx)?;
            let baseline = s(a, 6, ctx)?;
            let size = num(a, 4).clamp(1., 512.) as u32;
            let stroke = a.get(8).is_some_and(|v| v.to_boolean());
            with(|b| text_draw(b, id, &text, f(a, 1), f(a, 2), &family, size, &align, &baseline, f(a, 7), stroke)).map_err(err)?;
            undef
        }
        "getImageData" => {
            let (x, y, w, h) = (num(a, 0) as i32, num(a, 1) as i32, num(a, 2).clamp(0., 16384.) as u32, num(a, 3).clamp(0., 16384.) as u32);
            let data = canvas(id, |c| c.get_image_data(x, y, w, h))?.transpose().map_err(err)?.unwrap_or_else(|| vec![0; w as usize * h as usize * 4]);
            Ok(JsArrayBuffer::from_byte_block(data, ctx)?.into())
        }
        "putImageData" => {
            // buffer, w, h, x, y, [dx, dy, dw, dh]
            let data = crate::host::bytes_arg(a, 0).unwrap_or_default();
            let dirty = (a.len() >= 9).then(|| [num(a, 5) as i32, num(a, 6) as i32, num(a, 7) as i32, num(a, 8) as i32]);
            canvas(id, |c| c.put_image_data(&data, num(a, 1) as u32, num(a, 2) as u32, num(a, 3) as i32, num(a, 4) as i32, dirty))?.transpose().map_err(err)?;
            undef
        }
        _ => Err(JsNativeError::typ().with_message(format!("unknown canvas op {sub}")).into()),
    }
}

/// Lays out `text` from host glyphs and paints it on canvas `id`.
#[allow(clippy::too_many_arguments)]
fn text_draw(b: &mut Bridge, id: u32, text: &str, x: f32, y: f32, family: &str, size: u32, align: &str, baseline: &str, max_width: f32, stroke: bool) -> Result<()> {
    let mut glyphs = Vec::new();
    let mut width = 0f32;
    for c in text.chars() {
        let g = b.glyph(family, size, c)?;
        width += g.4;
        glyphs.push(g);
    }
    if glyphs.is_empty() {
        return Ok(());
    }
    let line_width = b.canvases.get(&id).map_or(1., |c| c.state.line_width);
    let r = if stroke { (line_width / 2.).ceil().clamp(1., 32.) as usize } else { 0 };
    let pad = size as usize / 2 + 4 + r;
    let h = size as usize * 3 / 2 + 4 + 2 * r;
    let w = width.ceil() as usize + 2 * pad;
    let mut cov = vec![0u8; w * h];
    let mut pen = pad as f32;
    for g in &glyphs {
        let (mask, gw, gh, left) = (&g.0, g.1, g.2, g.3);
        let gx = (pen + left).round() as i64;
        for row in 0..gh {
            let ty = row + r;
            if ty >= h {
                break;
            }
            for col in 0..gw {
                let tx = gx + col as i64;
                if tx < 0 || tx as usize >= w {
                    continue;
                }
                let d = &mut cov[ty * w + tx as usize];
                *d = (*d).max(mask[row * gw + col]);
            }
        }
        pen += g.4;
    }
    if stroke {
        let o = crysirror_text::glyph_coverage::disk_outline(&cov, w, h, r as u8)?;
        // The outline buffer grows by r on each side; crop back.
        let (ow, _) = (o.size[0] as usize, o.size[1] as usize);
        let mut cropped = vec![0u8; w * h];
        for row in 0..h {
            let src = (row + r) * ow + r;
            cropped[row * w..row * w + w].copy_from_slice(&o.pixels[src..src + w]);
        }
        cov = cropped;
    }
    let scale = if max_width > 0. && width > max_width { max_width / width } else { 1. };
    let total = width * scale;
    let left = match align {
        "center" => x - total / 2.,
        "right" | "end" => x - total,
        _ => x,
    };
    let base_y = match baseline {
        "top" | "hanging" => y + size as f32 * 0.8,
        "middle" => y + size as f32 * 0.35,
        "bottom" | "ideographic" => y - size as f32 * 0.2,
        _ => y,
    };
    // Glyph images put the baseline at size + 2 below their top.
    let top = base_y - (size as f32 + 2.) - r as f32;
    if let Some(c) = b.canvases.get_mut(&id) {
        c.draw_coverage(&cov, w as u32, h as u32, left - pad as f32 * scale, top, scale, stroke)?;
    }
    Ok(())
}

impl Bridge {
    /// A draw source: kind 0 is a canvas (its current pixels), 1 an image.
    pub fn source(&self, kind: f64, id: u32) -> Option<Source> {
        if kind == 0. { self.canvases.get(&id).and_then(Canvas2d::source) } else { self.images.get(&id).map(|i| i.source.clone()) }
    }
}
