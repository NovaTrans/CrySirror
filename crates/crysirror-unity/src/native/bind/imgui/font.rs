// SPDX-License-Identifier: MPL-2.0
//! GUIStyle uses its explicit font, then the GUISkin default, then Arial.ttf.
use super::{Bags, Engine, R, Runtime, Shared, Value, on, ptr};
use crate::native::bind::{text, values::NativeValue};
use crate::native::{host, math::f32_arg};

const STYLE: &str = "UnityEngine.GUIStyle";

fn property(bags: &Bags, style: isize, name: &str) -> Value {
    bags.values
        .get(&(style, name.to_owned()))
        .map_or(Value::Null, |(v, _)| v.clone())
}

fn metrics(e: &Engine, vm: &mut Runtime, style: isize) -> R<(Value, i32, u8)> {
    let (mut font, size, flags) = {
        let bags = e.bags()?;
        let mut font = property(&bags, style, "font");
        if e.world()?.try_id(&font).is_none() {
            font = bags
                .default_font
                .as_ref()
                .map_or(Value::Null, |root| Value::Object(root.object()));
        }
        (
            font,
            property(&bags, style, "fontSize"),
            property(&bags, style, "fontStyle"),
        )
    };
    if e.world()?.try_id(&font).is_none() {
        font = text::builtin_font(e, vm)?;
    }
    let size = if size.is_null() { 0 } else { size.as_i32()? };
    let flags = if flags.is_null() {
        0
    } else {
        flags.as_i32()? as u8
    };
    Ok((font, size, flags))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(
        vm,
        e,
        STYLE,
        &["GetFontInternal", "GetFontInternalDuringLoadingThread"],
        0,
        false,
        |e, vm, a| {
            let style = ptr(vm, &a[0])?;
            Ok(Some(property(&*e.bags()?, style, "font")))
        },
    );
    on(vm, e, STYLE, &["SetFontInternal"], 1, false, |e, vm, a| {
        let style = ptr(vm, &a[0])?;
        let root = if let Value::Object(o) = a[1] {
            Some(vm.root(o)?)
        } else {
            None
        };
        e.bags()?
            .values
            .insert((style, "font".into()), (a[1].clone(), root));
        Ok(None)
    });
    on(vm, e, STYLE, &["SetDefaultFont"], 1, true, |e, vm, a| {
        e.bags()?.default_font = if let Value::Object(o) = a[0] {
            Some(vm.root(o)?)
        } else {
            None
        };
        Ok(None)
    });
    on(
        vm,
        e,
        STYLE,
        &["Internal_GetLineHeight"],
        1,
        true,
        |e, vm, a| {
            let (font, size, _) = metrics(e, vm, a[0].as_native_int()?)?;
            Ok(Some(Value::F32(text::style_line_height(
                e, vm, &font, size,
            )?)))
        },
    );
    for (argc, static_call) in [(3, true), (2, false)] {
        on(
            vm,
            e,
            STYLE,
            &["Internal_GetNumCharactersThatFitWithinWidth"],
            argc,
            static_call,
            move |e, vm, a| {
                let style = if static_call {
                    a[0].as_native_int()?
                } else {
                    ptr(vm, &a[0])?
                };
                let (font, size, flags) = metrics(e, vm, style)?;
                let mut width = f32_arg(&a[2])?;
                // get_padding in all three managed profiles selects offset index 2.
                if let Some(&offset) = e.bags()?.offsets.get(&(style, 2)) {
                    let NativeValue::Offset([left, right, _, _]) = e.native_get(offset)? else {
                        return Err(host("GUIStyle padding is not a RectOffset"));
                    };
                    width -= left.wrapping_add(right) as f32;
                }
                let units = if a[1].is_null() {
                    Vec::new()
                } else {
                    vm.string_value(&a[1])?
                };
                Ok(Some(Value::I32(text::fitting_units(
                    e, vm, &font, size, flags, &units, width,
                )?)))
            },
        );
    }
    // ---- Measurement: font advances, line height, padding, word wrap ----
    fn content_text(vm: &mut Runtime, content: &Value) -> R<Vec<u16>> {
        let Value::Object(o) = content else { return Ok(Vec::new()) };
        let t = vm.get_field(*o, "m_Text")?;
        Ok(if t.is_null() { Vec::new() } else { vm.string_value(&t)? })
    }
    fn padding(e: &Engine, style: isize) -> R<[f32; 4]> {
        Ok(match e.bags()?.offsets.get(&(style, 2)).copied() {
            Some(offset) => match e.native_get(offset)? {
                NativeValue::Offset([l, r, t, b]) => [l as f32, r as f32, t as f32, b as f32],
                _ => [0.0; 4],
            },
            None => [0.0; 4],
        })
    }
    fn word_wrap(e: &Engine, style: isize) -> bool {
        e.bags().ok().is_some_and(|b| matches!(property(&b, style, "wordWrap"), Value::I32(v) if v != 0))
    }
    /// Lines (as unit ranges) laid out within `width`, breaking at spaces.
    fn lines(advances: &[f32], units: &[u16], width: Option<f32>) -> Vec<(usize, usize, f32)> {
        let mut out = Vec::new();
        let (mut start, mut w, mut last_space) = (0usize, 0f32, None::<(usize, f32)>);
        let mut i = 0;
        while i < units.len() {
            if units[i] == u16::from(b'\n') {
                out.push((start, i, w));
                start = i + 1;
                w = 0.0;
                last_space = None;
                i += 1;
                continue;
            }
            if units[i] == u16::from(b' ') {
                last_space = Some((i, w));
            }
            if let Some(limit) = width && w + advances[i] > limit && i > start {
                if let Some((sp, sw)) = last_space.filter(|(sp, _)| *sp > start) {
                    out.push((start, sp, sw));
                    start = sp + 1;
                    w = advances[start..=i].iter().sum::<f32>() - advances[i];
                } else {
                    out.push((start, i, w));
                    start = i;
                    w = 0.0;
                }
                last_space = None;
                continue;
            }
            w += advances[i];
            i += 1;
        }
        out.push((start, units.len(), w));
        out
    }
    fn measure(e: &Engine, vm: &mut Runtime, style: isize, content: &Value, width: Option<f32>) -> R<(f32, f32)> {
        let (font, size, flags) = metrics(e, vm, style)?;
        let units = content_text(vm, content)?;
        let advances = text::unit_advances(e, vm, &font, size, flags, &units)?;
        let pad = padding(e, style)?;
        let inner = width.map(|w| (w - pad[0] - pad[1]).max(0.0));
        let laid = lines(&advances, &units, inner);
        let line = text::style_line_height(e, vm, &font, size)?;
        let w = laid.iter().map(|l| l.2).fold(0.0, f32::max);
        Ok((w + pad[0] + pad[1], laid.len() as f32 * line + pad[2] + pad[3]))
    }
    on(vm, e, STYLE, &["Internal_CalcSize"], 3, true, |e, vm, a| {
        let (w, h) = measure(e, vm, a[0].as_native_int()?, &a[1], None)?;
        e.layouts.put_vec2(vm, &a[2], glam::Vec2::new(w, h))?;
        Ok(None)
    });
    on(vm, e, STYLE, &["Internal_CalcSize_Injected"], 2, false, |e, vm, a| {
        let style = ptr(vm, &a[0])?;
        let (w, h) = measure(e, vm, style, &a[1], None)?;
        e.layouts.put_vec2(vm, &a[2], glam::Vec2::new(w, h))?;
        Ok(None)
    });
    on(vm, e, STYLE, &["Internal_CalcHeight"], 3, true, |e, vm, a| {
        let style = a[0].as_native_int()?;
        let width = f32_arg(&a[2])?;
        let wrap = word_wrap(e, style);
        Ok(Some(Value::F32(measure(e, vm, style, &a[1], wrap.then_some(width))?.1)))
    });
    on(vm, e, STYLE, &["Internal_CalcHeight"], 2, false, |e, vm, a| {
        let style = ptr(vm, &a[0])?;
        let width = f32_arg(&a[2])?;
        let wrap = word_wrap(e, style);
        Ok(Some(Value::F32(measure(e, vm, style, &a[1], wrap.then_some(width))?.1)))
    });
    on(vm, e, STYLE, &["INTERNAL_CALL_Internal_CalcSizeWithConstraints"], 4, true, |e, vm, a| {
        let style = a[0].as_native_int()?;
        let max = e.layouts.vec2(vm, &a[2])?;
        let (w, h) = measure(e, vm, style, &a[1], (max.x > 0.0 && word_wrap(e, style)).then_some(max.x))?;
        let (w, h) = (if max.x > 0.0 { w.min(max.x) } else { w }, if max.y > 0.0 { h.min(max.y) } else { h });
        e.layouts.put_vec2(vm, &a[3], glam::Vec2::new(w, h))?;
        Ok(None)
    });
    on(vm, e, STYLE, &["Internal_CalcSizeWithConstraints_Injected"], 3, false, |e, vm, a| {
        let style = ptr(vm, &a[0])?;
        let max = e.layouts.vec2(vm, &a[2])?;
        let (w, h) = measure(e, vm, style, &a[1], (max.x > 0.0 && word_wrap(e, style)).then_some(max.x))?;
        let (w, h) = (if max.x > 0.0 { w.min(max.x) } else { w }, if max.y > 0.0 { h.min(max.y) } else { h });
        e.layouts.put_vec2(vm, &a[3], glam::Vec2::new(w, h))?;
        Ok(None)
    });
    // Minimum width: the widest word when wrapping (else the full text);
    // maximum: the unwrapped text. Both include the padding.
    fn min_max(e: &Engine, vm: &mut Runtime, style: isize, content: &Value) -> R<(f32, f32)> {
        let (max, _) = measure(e, vm, style, content, None)?;
        if !word_wrap(e, style) {
            return Ok((max, max));
        }
        let (font, size, flags) = metrics(e, vm, style)?;
        let units = content_text(vm, content)?;
        let advances = text::unit_advances(e, vm, &font, size, flags, &units)?;
        let pad = padding(e, style)?;
        let mut widest = 0f32;
        let mut word = 0f32;
        for (u, a) in units.iter().zip(&advances) {
            if *u == u16::from(b' ') || *u == u16::from(b'\n') {
                widest = widest.max(word);
                word = 0.0;
            } else {
                word += a;
            }
        }
        Ok((widest.max(word) + pad[0] + pad[1], max))
    }
    on(vm, e, STYLE, &["Internal_CalcMinMaxWidth_Injected"], 2, false, |e, vm, a| {
        let style = ptr(vm, &a[0])?;
        let (min, max) = min_max(e, vm, style, &a[1])?;
        e.layouts.put_vec2(vm, &a[2], glam::Vec2::new(min, max))?;
        Ok(None)
    });
    on(vm, e, STYLE, &["Internal_CalcMinMaxWidth"], 4, true, |e, vm, a| {
        let (min, max) = min_max(e, vm, a[0].as_native_int()?, &a[1])?;
        crate::native::math::put(vm, &a[2], Value::F32(min))?;
        crate::native::math::put(vm, &a[3], Value::F32(max))?;
        Ok(None)
    });
    // Cursor position <-> string index on the first laid-out line set.
    fn cursor_point(e: &Engine, vm: &mut Runtime, style: isize, rect: [f32; 4], content: &Value, index: usize) -> R<glam::Vec2> {
        let (font, size, flags) = metrics(e, vm, style)?;
        let units = content_text(vm, content)?;
        let advances = text::unit_advances(e, vm, &font, size, flags, &units)?;
        let pad = padding(e, style)?;
        let line = text::style_line_height(e, vm, &font, size)?;
        let laid = lines(&advances, &units, word_wrap(e, style).then_some(rect[2] - pad[0] - pad[1]));
        let index = index.min(units.len());
        let (row, l) = laid.iter().enumerate().find(|(_, l)| index <= l.1).unwrap_or((laid.len() - 1, laid.last().unwrap()));
        let x: f32 = advances[l.0..index.max(l.0).min(l.1)].iter().sum();
        Ok(glam::Vec2::new(rect[0] + pad[0] + x, rect[1] + pad[2] + row as f32 * line))
    }
    fn cursor_index(e: &Engine, vm: &mut Runtime, style: isize, rect: [f32; 4], content: &Value, at: glam::Vec2) -> R<i32> {
        let (font, size, flags) = metrics(e, vm, style)?;
        let units = content_text(vm, content)?;
        let advances = text::unit_advances(e, vm, &font, size, flags, &units)?;
        let pad = padding(e, style)?;
        let line = text::style_line_height(e, vm, &font, size)?.max(1.0);
        let laid = lines(&advances, &units, word_wrap(e, style).then_some(rect[2] - pad[0] - pad[1]));
        let row = (((at.y - rect[1] - pad[2]) / line).floor().max(0.0) as usize).min(laid.len() - 1);
        let (start, end, _) = laid[row];
        let mut x = rect[0] + pad[0];
        for i in start..end {
            if at.x < x + advances[i] * 0.5 {
                return Ok(i as i32);
            }
            x += advances[i];
        }
        Ok(end as i32)
    }
    on(vm, e, STYLE, &["INTERNAL_CALL_Internal_GetCursorPixelPosition"], 5, true, |e, vm, a| {
        let rect = e.layouts.rect(vm, &a[1])?;
        let p = cursor_point(e, vm, a[0].as_native_int()?, rect, &a[2], a[3].as_i32()?.max(0) as usize)?;
        e.layouts.put_vec2(vm, &a[4], p)?;
        Ok(None)
    });
    on(vm, e, STYLE, &["Internal_GetCursorPixelPosition_Injected"], 4, false, |e, vm, a| {
        let style = ptr(vm, &a[0])?;
        let rect = e.layouts.rect(vm, &a[1])?;
        let p = cursor_point(e, vm, style, rect, &a[2], a[3].as_i32()?.max(0) as usize)?;
        e.layouts.put_vec2(vm, &a[4], p)?;
        Ok(None)
    });
    on(vm, e, STYLE, &["INTERNAL_CALL_Internal_GetCursorStringIndex"], 4, true, |e, vm, a| {
        let rect = e.layouts.rect(vm, &a[1])?;
        let at = e.layouts.vec2(vm, &a[3])?;
        Ok(Some(Value::I32(cursor_index(e, vm, a[0].as_native_int()?, rect, &a[2], at)?)))
    });
    on(vm, e, STYLE, &["Internal_GetCursorStringIndex_Injected"], 3, false, |e, vm, a| {
        let style = ptr(vm, &a[0])?;
        let rect = e.layouts.rect(vm, &a[1])?;
        let at = e.layouts.vec2(vm, &a[3])?;
        Ok(Some(Value::I32(cursor_index(e, vm, style, rect, &a[2], at)?)))
    });
    on(vm, e, STYLE, &["Internal_GetSelectedRenderedText_Injected"], 4, false, |e, vm, a| {
        let units = content_text(vm, &a[2])?;
        let (s, c) = (a[3].as_i32()?.max(0) as usize, a[4].as_i32()?.max(0) as usize);
        let (lo, hi) = (s.min(c).min(units.len()), s.max(c).min(units.len()));
        let t = String::from_utf16_lossy(&units[lo..hi]);
        e.string(vm, &t)
    });
    // Drawing belongs to the OnGUI repaint pass, which this player does not render.
    on(vm, e, STYLE, &["INTERNAL_CALL_Internal_Draw2", "INTERNAL_CALL_Internal_DrawCursor"], 5, true, |_, _, _| Ok(None));
    on(vm, e, STYLE, &["Internal_DrawWithTextSelection"], 2, true, |_, _, _| Ok(None));
    on(vm, e, STYLE, &["Internal_DrawWithTextSelection_Injected"], 11, false, |_, _, _| Ok(None));
    on(vm, e, STYLE, &["SetMouseTooltip_Injected"], 2, true, |_, _, _| Ok(None));
}
