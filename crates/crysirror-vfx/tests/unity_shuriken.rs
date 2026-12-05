// SPDX-License-Identifier: MPL-2.0
//! Birth ranges, radial emission, start delay, velocity and speed limits
//! (the capabilities Unity ParticleSystem import maps onto).
use crysirror_vfx::*;
use glam::{Mat4, Vec3};

fn input(emitter: EmitterSpec) -> SystemInstance {
    SystemInstance {
        key: 9,
        client: 1,
        transform: Mat4::IDENTITY.to_cols_array_2d(),
        spec: SystemSpec { emitters: vec![emitter], fixed_step_hz: 10, ..Default::default() },
    }
}

fn base() -> EmitterSpec {
    EmitterSpec {
        id: "unity".into(),
        capacity: 256,
        spawn: SpawnSpec { rate: 10.0.into(), duration: 10., ..Default::default() },
        initialize: InitSpec { lifetime: [10.; 2], speed: [0.; 2], spread_degrees: 0., ..Default::default() },
        ..Default::default()
    }
}

#[test]
fn start_delay_holds_rate_and_time_zero_bursts() {
    let mut e = base();
    e.spawn.delay = 1.;
    e.spawn.bursts = vec![Burst { time: 0., count: 5 }];
    let mut world = CpuWorld::default();
    let held = world.advance(&[input(e.clone())], 900).unwrap();
    assert!(held.emitters[0].particles.is_empty());
    let after = world.advance(&[input(e)], 600).unwrap();
    // 5 burst particles at the end of the delay plus ~0.5 s of rate.
    let n = after.emitters[0].particles.len();
    assert!((9..=11).contains(&n), "{n} particles");
}

#[test]
fn birth_ranges_stay_within_their_bounds_and_vary() {
    let mut e = base();
    e.initialize.color = [1., 0., 0., 1.];
    e.initialize.color_max = Some([0., 0., 1., 1.]);
    e.initialize.size = [1., 1.];
    e.initialize.size_max = Some([3., 3.]);
    let mut world = CpuWorld::default();
    let f = world.advance(&[input(e)], 3000).unwrap();
    let p = &f.emitters[0].particles;
    assert!(p.len() > 10);
    assert!(p.iter().all(|p| (1.0..=3.0).contains(&p.size[0]) && (p.color[0] + p.color[2] - 1.).abs() < 1e-4));
    assert!(p.iter().any(|p| p.size[0] < 1.5) && p.iter().any(|p| p.size[0] > 2.5));
}

#[test]
fn radial_sphere_emission_points_away_from_the_centre() {
    let mut e = base();
    e.initialize.shape = SpawnShape::Sphere { radius: 1., surface: true };
    e.initialize.speed = [2.; 2];
    e.initialize.radial = true;
    let mut world = CpuWorld::default();
    let f = world.advance(&[input(e)], 1000).unwrap();
    for p in f.emitters[0].particles.iter() {
        let (x, v) = (Vec3::from_array(p.position), Vec3::from_array(p.velocity));
        assert!(x.normalize().dot(v.normalize()) > 0.999, "{x} {v}");
    }
}

#[test]
fn velocity_displaces_without_changing_velocity_and_limit_clamps_speed() {
    let mut e = base();
    e.initialize.speed = [10.; 2];
    e.update = vec![Module::Velocity { value: [1., 0., 0.].into() }, Module::LimitSpeed { max: 2.0.into(), dampen: 1. }];
    let mut world = CpuWorld::default();
    let f = world.advance(&[input(e)], 1000).unwrap();
    let p = &f.emitters[0].particles;
    assert!(!p.is_empty());
    for p in p.iter() {
        let v = Vec3::from_array(p.velocity);
        assert!((v.length() - 2.).abs() < 1e-4 && v.x.abs() < 1e-4, "{v}");
    }
    assert!(p.iter().any(|p| p.position[0] > 0.5));
}
