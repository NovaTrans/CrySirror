// SPDX-License-Identifier: MPL-2.0
//! Positional sound in the DirectSound 3D model, rendered to stereo the way
//! its default algorithm (DS3DALG_NO_VIRTUALIZATION) does: a gain, a
//! left/right balance and a Doppler frequency ratio per source.
//!
//! Coordinates are left-handed (x right, y up, z forward). The documented
//! laws: within the minimum distance the source is at full volume; beyond
//! it every doubling of distance lowers the level by 6 dB, scaled by the
//! listener's rolloff factor; past the maximum distance the level holds (or
//! the source is muted when `mute_at_max`). Inside the inner cone angle the
//! level is full, outside the outer angle it is the outside volume, and in
//! between it is interpolated in decibels. Doppler shifts the frequency by
//! (c + v_listener) / (c + v_source) along the line between them, with
//! c = 343.3 m/s in world units (`distance_factor` metres per unit) and the
//! velocities scaled by the doppler factor. Head-relative sources are given
//! in the listener's frame; disabled sources play at the listener's head.

/// DS3D_DEFAULTMAXDISTANCE etc. are the caller's defaults; this is the
/// speed of sound DirectSound uses.
pub const SPEED_OF_SOUND: f32 = 343.3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Listener3d {
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub front: [f32; 3],
    pub top: [f32; 3],
    pub distance_factor: f32,
    pub rolloff: f32,
    pub doppler: f32,
}

impl Default for Listener3d {
    fn default() -> Self {
        Self { position: [0.; 3], velocity: [0.; 3], front: [0., 0., 1.], top: [0., 1., 0.], distance_factor: 1., rolloff: 1., doppler: 1. }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode3d {
    Normal,
    HeadRelative,
    Disabled,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Source3d {
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    /// Inner and outer cone angles in degrees.
    pub cone_angles: [u32; 2],
    pub cone_orientation: [f32; 3],
    /// Level outside the outer cone, in decibels (<= 0).
    pub cone_outside_db: f32,
    pub min_distance: f32,
    pub max_distance: f32,
    pub mode: Mode3d,
    pub mute_at_max: bool,
}

impl Default for Source3d {
    fn default() -> Self {
        Self {
            position: [0.; 3],
            velocity: [0.; 3],
            cone_angles: [360, 360],
            cone_orientation: [0., 0., 1.],
            cone_outside_db: 0.,
            min_distance: 1.,
            max_distance: 1e9,
            mode: Mode3d::Normal,
            mute_at_max: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rendered3d {
    /// Level change in decibels (<= 0; -inf when muted).
    pub gain_db: f32,
    /// Balance from -1 (left) to 1 (right).
    pub pan: f32,
    /// Playback frequency multiplier.
    pub doppler_ratio: f32,
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn len(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}
fn unit(a: [f32; 3]) -> Option<[f32; 3]> {
    let l = len(a);
    (l > 1e-12 && l.is_finite()).then(|| [a[0] / l, a[1] / l, a[2] / l])
}

pub fn render(l: &Listener3d, s: &Source3d) -> Rendered3d {
    if s.mode == Mode3d::Disabled {
        return Rendered3d { gain_db: 0., pan: 0., doppler_ratio: 1. };
    }
    // the source relative to the listener, in the listener's frame
    let (rel, rel_world) = match s.mode {
        Mode3d::HeadRelative => (s.position, None),
        _ => {
            let w = sub(s.position, l.position);
            let front = unit(l.front).unwrap_or([0., 0., 1.]);
            let right = unit(cross(l.top, front)).unwrap_or([1., 0., 0.]);
            let up = cross(front, right);
            ([dot(w, right), dot(w, up), dot(w, front)], Some(w))
        }
    };
    let distance = len(rel);
    let min = s.min_distance.max(1e-6);
    let max = s.max_distance.max(min);
    let mut gain_db = if s.mute_at_max && distance > max {
        f32::NEG_INFINITY
    } else {
        let d = distance.clamp(min, max);
        -20. * (d / min).log10() * l.rolloff.max(0.)
    };
    // cone: the angle between the cone orientation and the listener
    let [inner, outer] = [s.cone_angles[0].min(360), s.cone_angles[1].min(360).max(s.cone_angles[0].min(360))];
    if inner < 360 && gain_db.is_finite() {
        let to_listener = match rel_world {
            Some(w) => [-w[0], -w[1], -w[2]],
            None => [-rel[0], -rel[1], -rel[2]],
        };
        if let (Some(a), Some(b)) = (unit(s.cone_orientation), unit(to_listener)) {
            let angle = dot(a, b).clamp(-1., 1.).acos().to_degrees() * 2.;
            let (inner, outer) = (inner as f32, outer as f32);
            let cone = if angle <= inner {
                0.
            } else if angle >= outer {
                s.cone_outside_db
            } else {
                s.cone_outside_db * (angle - inner) / (outer - inner).max(1e-6)
            };
            gain_db += cone;
        }
    }
    let pan = unit(rel).map_or(0., |u| u[0].clamp(-1., 1.));
    // Doppler along the source-listener line
    let doppler_ratio = match (rel_world, unit(rel_world.unwrap_or(rel))) {
        (Some(_), Some(n)) if l.doppler > 0. => {
            let c = SPEED_OF_SOUND / l.distance_factor.max(1e-6);
            let vl = dot(l.velocity, n) * l.doppler;
            let vs = dot(s.velocity, n) * l.doppler;
            ((c + vl) / (c + vs).max(c * 0.01)).clamp(0.1, 10.)
        }
        _ => 1.,
    };
    Rendered3d { gain_db, pan, doppler_ratio }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distance_pan_cone_and_doppler() {
        let l = Listener3d::default();
        let at = |p: [f32; 3]| render(&l, &Source3d { position: p, ..Default::default() });
        assert_eq!(at([0., 0., 1.]).gain_db, 0.);
        assert!((at([0., 0., 2.]).gain_db + 6.0206).abs() < 1e-3, "doubling is -6 dB");
        assert!((at([0., 0., 4.]).gain_db + 12.041).abs() < 1e-3);
        assert!((at([3., 0., 0.]).pan - 1.).abs() < 1e-6, "right");
        assert!((at([-3., 0., 0.]).pan + 1.).abs() < 1e-6, "left");
        // a listener turned to face +x hears a source at +z on its left
        let turned = Listener3d { front: [1., 0., 0.], ..Default::default() };
        assert!((render(&turned, &Source3d { position: [0., 0., 1.], ..Default::default() }).pan + 1.).abs() < 1e-6);
        // cone pointing away from the listener: outside volume
        let away = Source3d { position: [0., 0., 1.], cone_angles: [90, 180], cone_orientation: [0., 0., 1.], cone_outside_db: -20., ..Default::default() };
        assert!((render(&l, &away).gain_db + 20.).abs() < 1e-4);
        // approaching source raises the pitch
        let moving = Source3d { position: [0., 0., 10.], velocity: [0., 0., -34.33], ..Default::default() };
        let r = render(&l, &moving);
        assert!((r.doppler_ratio - 1. / 0.9).abs() < 1e-3, "{}", r.doppler_ratio);
        let muted = Source3d { position: [0., 0., 50.], max_distance: 10., mute_at_max: true, ..Default::default() };
        assert_eq!(render(&l, &muted).gain_db, f32::NEG_INFINITY);
    }
}
