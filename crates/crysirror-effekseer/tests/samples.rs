// SPDX-License-Identifier: MPL-2.0
//! Loads every local Effekseer sample effect. The samples are local
//! reference data (Effekseer's repository and its TestData submodule) and are
//! not distributed; the test passes vacuously when they are absent.
use crysirror_effekseer::Effect;
use std::path::{Path, PathBuf};

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n != ".git") {
                collect(&p, out);
            }
        } else if p.extension().is_some_and(|x| x == "efk" || x == "efkefc") {
            out.push(p);
        }
    }
}

pub fn sample_files() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../local/reference");
    let mut files = Vec::new();
    collect(&root.join("effekseer-samples"), &mut files);
    collect(&root.join("effekseer-testdata"), &mut files);
    files.sort();
    files
}

/// Files the 1.70e runtime cannot read either: they were written by
/// development editors whose layout differs from the released format of the
/// same version number, and no 1.70e test loads them at runtime.
const NOT_RUNTIME_DATA: &[(&str, &str)] = &[
    // Version 1700 without the trigger flags byte; used only for the
    // dependency listing tests (Dev/Unilities/test_js.html, test_python.py).
    ("Effects/17_Dependency/BasicRenderSettings_Blend.efkefc", "1700 without triggers"),
    ("Effects/17_Dependency/Curve01.efkefc", "1700 without triggers"),
    ("Effects/17_Dependency/Material_WorldPositionOffset.efkefc", "1700 without triggers"),
    ("Effects/17_Dependency/SoftParticle01.efkefc", "1700 without triggers"),
    // Version 9 without the normal/distortion image lists.
    ("Dev_Cpp_Test_Resource_culling.efk", "9 without normal/distortion lists"),
    // Version 7 with a 24-byte non-random UV scroll block.
    ("Dev_Cpp_Test_Resource_Simple_Ring_Shape2.efk", "7 with fixed UV scroll"),
];

#[test]
fn all_samples_load_completely() {
    let mut failures = Vec::new();
    let files = sample_files();
    for f in &files {
        let data = std::fs::read(f).unwrap();
        let path = f.to_string_lossy().replace('\\', "/");
        let excluded = NOT_RUNTIME_DATA.iter().any(|(n, _)| path.ends_with(n));
        match (Effect::load(&data, 1.0), excluded) {
            (Err(e), false) => failures.push(format!("{}: {e:#}", f.display())),
            (Ok(_), true) => failures.push(format!("{}: loads although listed as not runtime data", f.display())),
            _ => {}
        }
    }
    eprintln!("{} samples, {} failures", files.len(), failures.len());
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn all_samples_play_to_the_end() {
    use crysirror_effekseer::manager::{LoadedEffect, Manager};
    use std::sync::Arc;
    let mut report = Vec::new();
    let mut failures = Vec::new();
    for f in sample_files() {
        let path = f.to_string_lossy().replace('\\', "/");
        if NOT_RUNTIME_DATA.iter().any(|(n, _)| path.ends_with(n)) {
            continue;
        }
        let effect = Effect::load(&std::fs::read(&f).unwrap(), 1.0).unwrap();
        let loaded = Arc::new(LoadedEffect::new(effect));
        let mut m = Manager::new(4000);
        let h = m.play(loaded, glam::Vec3::ZERO, 0);
        let mut peak = 0;
        let mut frames = 0;
        for frame in 0..600 {
            m.update(1.0);
            if let Err(e) = m.check_finite() {
                failures.push(format!("{}: frame {frame}: {e}", f.display()));
                break;
            }
            peak = peak.max(m.instance_count(h));
            frames = frame;
            if !m.exists(h) {
                break;
            }
        }
        report.push(format!("{:>5} peak {:>4} {}", frames, peak, f.file_name().unwrap().to_string_lossy()));
    }
    eprintln!("{}", report.join("\n"));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The 1.52 runtime (RPG Maker MZ's) over the bodies it reads: every sample
/// whose first body is older than 1.7 plays without non-finite matrices and
/// draws.
#[test]
fn all_samples_play_on_the_1_52_runtime() {
    use crysirror_effekseer::manager::{LoadedEffect, Manager, Runtime, SeedSource};
    use std::sync::Arc;
    let mut failures = Vec::new();
    let mut played = 0;
    for f in sample_files() {
        let path = f.to_string_lossy().replace('\\', "/");
        if NOT_RUNTIME_DATA.iter().any(|(n, _)| path.ends_with(n)) {
            continue;
        }
        let data = std::fs::read(&f).unwrap();
        let Ok(effect) = Effect::load_up_to(&data, 1.0, 1600) else { continue };
        let loaded = Arc::new(LoadedEffect::new(effect));
        let mut m = Manager::new(4000);
        m.set_runtime(Runtime::V152);
        m.set_seed_source(SeedSource::Musl, 0);
        let h = m.play(loaded, glam::Vec3::ZERO, 0);
        played += 1;
        for frame in 0..600 {
            m.update(1.0);
            let _ = m.render(h);
            if let Err(e) = m.check_finite() {
                failures.push(format!("{}: frame {frame}: {e}", f.display()));
                break;
            }
            if !m.exists(h) {
                break;
            }
        }
    }
    eprintln!("{played} samples on the 1.52 runtime");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Every material of the TestData checkout loads, except the later file
/// format under `Materials_17`.
#[test]
fn reference_materials_load() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../local/reference/effekseer-testdata/Effects");
    let Ok(dirs) = std::fs::read_dir(&root) else { return };
    let mut count = 0;
    for dir in dirs.flatten().filter(|d| d.file_name() != "Materials_17") {
        for f in std::fs::read_dir(dir.path()).into_iter().flatten().flatten() {
            if f.path().extension().is_some_and(|e| e == "efkmat") {
                crysirror_effekseer::material::MaterialFile::load(&std::fs::read(f.path()).unwrap()).unwrap_or_else(|e| panic!("{}: {e:#}", f.path().display()));
                count += 1;
            }
        }
    }
    assert!(count > 0);
}

/// The TestData materials that offset vertex positions run on the CPU
/// vertex stage.
#[test]
fn reference_position_offsets_evaluate() {
    use crysirror_effekseer::material_eval::{VertexInputs, VertexProgram};
    use glam::{Vec2, Vec3};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../local/reference/effekseer-testdata/Effects");
    let Ok(dirs) = std::fs::read_dir(&root) else { return };
    let mut count = 0;
    for dir in dirs.flatten().filter(|d| d.file_name() != "Materials_17") {
        for f in std::fs::read_dir(dir.path()).into_iter().flatten().flatten() {
            if f.path().extension().is_none_or(|e| e != "efkmat") {
                continue;
            }
            let m = crysirror_effekseer::material::MaterialFile::load(&std::fs::read(f.path()).unwrap()).unwrap();
            if !m.offsets_positions() {
                continue;
            }
            let p = VertexProgram::new(&m, &vec![[0.5; 4]; m.uniforms.len()], 1., Vec3::new(0., 0., 10.)).unwrap();
            let inputs = VertexInputs {
                uv1: Vec2::splat(0.5),
                uv2: Vec2::splat(0.5),
                world_pos: Vec3::ZERO,
                normal: Vec3::Z,
                tangent: Vec3::X,
                binormal: Vec3::Y,
                color: [1.; 4],
                object_scale: Vec3::ONE,
                custom: [[1.; 4]; 2],
                model: false,
            };
            let o = p.offset(&inputs, &|_, _| [1.; 4]).unwrap_or_else(|e| panic!("{}: {e:#}", f.path().display()));
            assert!(o.is_finite());
            count += 1;
        }
    }
    assert!(count > 0);
}

/// Every runtime sample plays and renders in the left-handed system without
/// non-finite matrices (parity with the original is checked separately).
#[test]
fn all_samples_play_left_handed() {
    use crysirror_effekseer::coordinate::CoordinateSystem;
    use crysirror_effekseer::manager::{LoadedEffect, Manager};
    use std::sync::Arc;
    let mut failures = Vec::new();
    for f in sample_files() {
        let path = f.to_string_lossy().replace('\\', "/");
        if NOT_RUNTIME_DATA.iter().any(|(n, _)| path.ends_with(n)) {
            continue;
        }
        let effect = Effect::load(&std::fs::read(&f).unwrap(), 1.0).unwrap();
        let loaded = Arc::new(LoadedEffect::with_coordinate_system(effect, CoordinateSystem::Lh));
        let mut m = Manager::new(4000);
        m.set_coordinate_system(CoordinateSystem::Lh);
        let h = m.play(loaded, glam::Vec3::ZERO, 0);
        for frame in 0..120 {
            m.update(1.0);
            if let Err(e) = m.check_finite() {
                failures.push(format!("{}: frame {frame}: {e}", f.display()));
                break;
            }
            let _ = m.render(h);
            if !m.exists(h) {
                break;
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
