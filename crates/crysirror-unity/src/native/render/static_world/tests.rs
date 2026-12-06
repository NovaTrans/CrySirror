// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::managed::{Fields, Value as Field};
use crate::native::gfx::Pixels;
use crate::world6::TexEnv;
use glam::{Quat, Vec4};

fn fields(rows: &[(&str, Field)]) -> Fields {
    Fields(
        rows.iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    )
}
pub(super) fn serialized_triangle() -> Fields {
    let pos = [[-1f32, -1., 0.], [0., 1., 0.], [1., -1., 0.]];
    let bytes: Vec<_> = pos
        .into_iter()
        .flatten()
        .flat_map(f32::to_le_bytes)
        .collect();
    let channel = Field::Struct(fields(&[("dimension", Field::Int(3))]));
    let vd = Field::Struct(fields(&[
        ("m_VertexCount", Field::Int(3)),
        ("m_DataSize", Field::Bytes(bytes)),
        ("m_Channels", Field::Array(vec![channel])),
    ]));
    fields(&[
        ("m_VertexData", vd),
        ("m_IndexBuffer", Field::Bytes(vec![0, 0, 1, 0, 2, 0])),
        (
            "m_SubMeshes",
            Field::Array(vec![Field::Struct(fields(&[(
                "indexCount",
                Field::Int(3),
            )]))]),
        ),
    ])
}
pub(super) fn geometry() -> Geometry {
    let mut m = UnityMaterial {
        shader: "Unlit/Texture".into(),
        ..Default::default()
    };
    m.textures.insert(
        "_MainTex".into(),
        TexEnv {
            texture: crate::PPtr {
                file_id: 0,
                path_id: 21,
            },
            scale: [1.; 2],
            offset: [0.; 2],
        },
    );
    Geometry {
        mesh: 14,
        revision: 1,
        batch: None,
        materials: vec![Some(m)],
        textures: vec![(21, Some(5))],
        residual: Mat4::IDENTITY,
        rig: None,
    }
}

#[test]
fn serialized_mesh_uses_its_material_and_lands_in_the_unity_camera() {
    let decoded = crate::unity6::mesh(&serialized_triangle(), &|_| None).unwrap();
    let data = mesh::from_mesh6(&decoded);
    let rgba = [240, 28, 64, 255];
    let glb = model::build("triangle", &data, &geometry(), None, |id| {
        assert_eq!(id, 21);
        Ok(Some(Pixels {
            revision: 5,
            width: 1,
            height: 1,
            rgba: rgba.to_vec().into(),
        }))
    }, &mut model::ModelImages::embedded(&mut Default::default()))
    .unwrap()
    .unwrap();
    let model = crysirror_asset::pbr::load_pbr(&glb, |_| unreachable!()).unwrap();
    let p = &model.meshes[0][0];
    assert_eq!(p.indices, [0, 2, 1]);
    let material = &model.materials[p.material];
    assert!(material.unlit);
    assert_eq!(
        model.images[material.base_color_texture.unwrap()].levels[0],
        rgba
    );
    let unity =
        Mat4::from_rotation_translation(Quat::from_rotation_z(0.3), Vec3::new(1.5, 0.5, 6.));
    let (entity, residual) = split_transform(unity).unwrap();
    assert_eq!(residual, Mat4::IDENTITY);
    let v = camera::View {
        world_to_camera: Mat4::from_scale(Vec3::new(1., 1., -1.)),
        projection: Mat4::perspective_rh_gl(1., 2., 0.2, 50.),
        pixel: [0., 0., 400., 200.],
    };
    let c = camera_data(&v).unwrap();
    let world_view = Mat4::look_at_rh(c.eye.into(), c.target.into(), c.up.into());
    for (source, vertex) in data.positions.iter().zip(&p.vertices) {
        let clip = c.projection(2.)
            * world_view
            * entity.matrix()
            * Vec3::from_array(vertex.position).extend(1.);
        assert!(clip.z > 0. && clip.z < clip.w);
        let seen = Vec2::new((1. + clip.x / clip.w) * 200., (1. + clip.y / clip.w) * 100.);
        let expected = v
            .world_to_screen(unity.transform_point3(*source))
            .truncate();
        assert!(seen.abs_diff_eq(expected, 1e-4), "{seen} != {expected}");
    }
}

#[test]
fn sheared_parent_chain_and_layer_masks_are_preserved() {
    let matrix = Mat4::from_scale(Vec3::new(2., 1., 1.)) * Mat4::from_rotation_z(0.5);
    let (entity, residual) = split_transform(matrix).unwrap();
    let p = Vec3::new(1., 2., 3.);
    let mapped = entity
        .matrix()
        .transform_point3(x_mirror(residual.transform_point3(p)).into());
    assert!(mapped.abs_diff_eq(x_mirror(matrix.transform_point3(p)).into(), 1e-5));
    assert!(layer_matches(1 << 31, 31));
    assert!(!layer_matches(1 << 31, 0));
    assert!(!layer_matches(u32::MAX, -1));
}

#[test]
fn orthographic_camera_preserves_extents_and_rejects_oblique_projection() {
    let mut v = camera::View {
        world_to_camera: Mat4::IDENTITY,
        projection: Mat4::orthographic_rh_gl(-4., 8., -3., 5., 0.5, 250.),
        pixel: [0., 0., 320., 240.],
    };
    let c = camera_data(&v).unwrap();
    assert!(
        Vec4::from_array(c.orthographic.unwrap()).abs_diff_eq(Vec4::new(-4., 8., 5., -3.), 1e-5)
    );
    assert!((c.near - 0.5).abs() < 1e-4 && (c.far - 250.).abs() < 1e-3);
    v.projection.x_axis.z = 0.2;
    assert!(camera_data(&v).is_none());
}

#[test]
fn static_batch_range_and_absent_materials_do_not_publish_other_geometry() {
    let d = mesh::from_mesh6(&crate::unity6::mesh(&serialized_triangle(), &|_| None).unwrap());
    let mut g = geometry();
    g.materials = vec![Some(UnityMaterial {
        shader: "Standard".into(),
        ..Default::default()
    })];
    g.batch = Some((1, 1));
    assert!(model::build("bad-range", &d, &g, None, |_| unreachable!(), &mut model::ModelImages::embedded(&mut Default::default())).is_err());
    g.batch = Some((0, 1));
    g.materials.clear();
    assert!(
        model::build("empty", &d, &g, None, |_| unreachable!(), &mut model::ModelImages::embedded(&mut Default::default()))
            .unwrap()
            .is_none()
    );
}

pub(super) fn textured_triangle(
    data: &crate::native::gfx::MeshData,
    g: &Geometry,
    pose: Option<&AnimationState>,
) -> anyhow::Result<Vec<u8>> {
    model::build("triangle", data, g, pose, |_| {
        Ok(Some(Pixels {
            width: 1,
            height: 1,
            rgba: vec![255, 0, 0, 255].into(),
            revision: 1,
        }))
    }, &mut model::ModelImages::embedded(&mut Default::default()))?
    .context("triangle mesh was not emitted")
}

/// Use the player's real WorldView compositor and an isolated data directory.
pub(super) fn gpu_frame(
    glb: &[u8],
    transform: Transform,
    animation: Option<&AnimationState>,
) -> anyhow::Result<crysirror_image::ImageSurface> {
    use std::{
        fs,
        process::Command,
        time::{SystemTime, UNIX_EPOCH},
    };
    let player = std::env::var_os("CRYSIRROR_UNITY_TEST_PLAYER")
        .context("set CRYSIRROR_UNITY_TEST_PLAYER")?;
    let root = std::env::temp_dir().join(format!(
        "crysirror-mono-mesh-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    ));
    let assets = root.join("assets");
    fs::create_dir_all(&assets)?;
    fs::write(assets.join("triangle.glb"), glb)?;
    let view = camera::View {
        world_to_camera: Mat4::from_scale(Vec3::new(1., 1., -1.)),
        projection: Mat4::perspective_rh_gl(1., 1., 0.2, 20.),
        pixel: [0., 0., 128., 128.],
    };
    let project = json!({"schema":2,"name":"Unity static mesh test","content_revision":"test-1","canvas":[128,128],"background":[0,0,0,255],"assets":"assets","scene3d":{"camera":camera_data(&view).unwrap(),"meshes":[]},"clients":[{"name":"game","adapter":"crysirror-script-v1","game":"static","systems":{
        "entities":[{"id":1,"name":"triangle","transform":transform,"animation":animation,"geometry":{"kind":"scene","asset":"triangle.glb"}}],
        "environment":{"show_sky":false,"bloom":0,"sun":null,"tonemap":"none","temporal_aa":false,"ambient_occlusion":0},
        "layers":[{"id":1,"order":[-10000,0],"rect":[0,0,128,128],"paint":{"kind":"solid","color":[0,0,255,255]}},
        {"id":2,"order":[-10000,1],"rect":[0,0,128,128],"paint":{"kind":"world_view"}}]
    }}]});
    let spec = root.join("project.json");
    fs::write(&spec, serde_json::to_vec(&project)?)?;
    let frame = root.join("frame.png");
    let out = Command::new(player)
        .arg("render")
        .arg(&spec)
        .arg("--output")
        .arg(&frame)
        .args(["--frames", "3"])
        .arg("--data-dir")
        .arg(root.join("data"))
        .output()?;
    anyhow::ensure!(
        out.status.success(),
        "GPU render failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    eprintln!("GPU frame {}", frame.display());
    Ok(crysirror_image::decode_standard(&fs::read(&frame)?)?)
}

pub(super) fn pixel(image: &crysirror_image::ImageSurface, x: usize, y: usize) -> [u8; 4] {
    let off = (y * image.width as usize + x) * 4;
    image.rgba[off..off + 4].try_into().unwrap()
}

#[test]
#[ignore = "requires CRYSIRROR_UNITY_TEST_PLAYER and a working graphics device"]
fn desktop_gpu_rasterizes_static_mesh_over_the_camera_clear() -> anyhow::Result<()> {
    let d = mesh::from_mesh6(&crate::unity6::mesh(&serialized_triangle(), &|_| None)?);
    let glb = textured_triangle(&d, &geometry(), None)?;
    let image = gpu_frame(
        &glb,
        split_transform(Mat4::from_translation(Vec3::Z * 4.))
            .unwrap()
            .0,
        None,
    )?;
    assert_eq!(pixel(&image, 64, 64), [255, 0, 0, 255]);
    assert_eq!(pixel(&image, 2, 2), [0, 0, 255, 255]);
    Ok(())
}

#[test]
fn serialized_2017_mesh_preserves_uv0_and_color_in_their_original_slots() {
    let mut channels = Vec::new();
    for (offset, format, dimension) in [(0, 0, 3), (0, 0, 0), (12, 2, 4), (16, 0, 2)] {
        channels.push(Field::Struct(fields(&[
            ("offset", Field::Int(offset)),
            ("format", Field::Int(format)),
            ("dimension", Field::Int(dimension)),
        ])));
    }
    let mut data = vec![0u8; 12];
    data.extend([255, 0, 0, 255]);
    data.extend(0.125f32.to_le_bytes());
    data.extend(0.75f32.to_le_bytes());
    let f = fields(&[(
        "m_VertexData",
        Field::Struct(fields(&[
            ("m_VertexCount", Field::Int(1)),
            ("m_Channels", Field::Array(channels)),
            ("m_DataSize", Field::Bytes(data)),
        ])),
    )]);
    let m = crate::unity6::mesh_for_version(&f, &|_| None, "2017.4.24f1").unwrap();
    assert_eq!(m.uv[0], [[0.125, 0.75]]);
    assert_eq!(m.colors, [[1., 0., 0., 1.]]);
    assert!(m.tangents.is_empty());
}

#[test]
fn model_texture_conversion_is_lazy_per_usage_and_observes_pixel_revisions() -> anyhow::Result<()> {
    use std::cell::Cell;
    let data = mesh::from_mesh6(&crate::unity6::mesh(&serialized_triangle(), &|_| None)?);
    let geometry = geometry();
    let mut encoded = model::EncodedImages::new();
    let decodes = Cell::new(0);
    let revision = Cell::new(0);
    let lookup = |_| Ok(revision.get());
    let mut images = model::ModelImages { encoded: &mut encoded, revision: Some(&lookup), publish: None };
    let mut build = || {
        model::build("texture", &data, &geometry, None, |_| {
            decodes.set(decodes.get() + 1);
            Ok(Some(Pixels { width: 1, height: 1, revision: revision.get(),
                rgba: vec![revision.get() as u8, 0, 0, 255].into() }))
        }, &mut images)
    };
    let first = build()?.unwrap();
    let first_decodes = decodes.get();
    assert!(first_decodes > 0);
    assert_eq!(first, build()?.unwrap());
    assert_eq!(decodes.get(), first_decodes);
    revision.set(250);
    assert_ne!(first, build()?.unwrap());
    assert_eq!(decodes.get(), first_decodes * 2);
    Ok(())
}
