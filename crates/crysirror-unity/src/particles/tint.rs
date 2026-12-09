// SPDX-License-Identifier: MPL-2.0
use super::*;
use anyhow::bail;

fn constant(value: [f32; 4]) -> ColorCurve {
    ColorCurve::linear(value, value)
}

fn track(fields: Option<&Fields>) -> ColorCurve {
    let Some(g) = fields else {
        return constant([1.; 4]);
    };
    let fixed = g.int("m_Mode") == Some(1);
    let mut times = vec![0.0_f32, 1.0];
    for (count, prefix) in [("m_NumColorKeys", "ctime"), ("m_NumAlphaKeys", "atime")] {
        let n = g.int(count).unwrap_or(0).clamp(0, 8) as usize;
        for i in 0..n {
            let time = (g.int(&format!("{prefix}{i}")).unwrap_or(0) as f32 / 65535.).clamp(0., 1.);
            if !fixed {
                times.push(time);
            } else if time < 1. && i + 1 < n {
                // Fixed gradients jump immediately after each previous key.
                // Keep both representable sides for independently timed RGB/alpha.
                times.extend([time, time.next_up()]);
            }
        }
    }
    times.sort_by(f32::total_cmp);
    times.dedup();
    ColorCurve {
        keys: times
            .into_iter()
            .map(|time| ColorKey {
                time,
                value: gradient(g, time),
            })
            .collect(),
        interpolation: Interpolation::Linear,
    }
}

pub(super) fn over_life(g: &Fields) -> Result<Module> {
    let mode = g.int("minMaxState").unwrap_or(0);
    let (first, second) = match mode {
        0 => (constant(color(g.get("maxColor"))), None),
        1 | 4 => (track(g.fields("maxGradient")), None),
        2 => (
            constant(color(g.get("minColor"))),
            Some(constant(color(g.get("maxColor")))),
        ),
        3 => (
            track(g.fields("minGradient")),
            Some(track(g.fields("maxGradient"))),
        ),
        other => bail!("unsupported particle lifetime gradient mode {other}"),
    };
    Ok(Module::TintOverLife {
        first: first.into(),
        second: second.map(Into::into),
        random_time: mode == 4,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_times_preserve_blends_and_fixed_edges() {
        for mode in [0, 1] {
            let g = Fields(vec![
                ("m_Mode".into(), Value::Int(mode)),
                ("m_NumColorKeys".into(), Value::Int(3)),
                ("m_NumAlphaKeys".into(), Value::Int(3)),
                ("key0".into(), Value::Floats(vec![1., 0., 0., 0.])),
                ("key1".into(), Value::Floats(vec![0., 1., 0., 1.])),
                ("key2".into(), Value::Floats(vec![0., 0., 1., 0.25])),
                ("ctime0".into(), Value::Int(0)),
                ("ctime1".into(), Value::Int(23456)),
                ("ctime2".into(), Value::Int(59999)),
                ("atime0".into(), Value::Int(1234)),
                ("atime1".into(), Value::Int(37321)),
                ("atime2".into(), Value::Int(65535)),
            ]);
            let curve = track(Some(&g));
            curve.validate().unwrap();
            for word in [0, 1234, 9801, 23456, 31010, 37321, 55915, 59999, 65535] {
                let t = word as f32 / 65535.;
                for x in [t.next_down().max(0.), t, t.next_up().min(1.)] {
                    let expected = gradient(&g, x);
                    let actual = curve.sample(x);
                    assert!(
                        actual
                            .iter()
                            .zip(expected)
                            .all(|(a, b)| (a - b).abs() < 1e-5),
                        "{mode} {x}: {actual:?} {expected:?}"
                    );
                }
            }
        }
    }
}
