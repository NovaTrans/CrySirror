// SPDX-License-Identifier: MPL-2.0
//! Camera: serialized settings, view/projection matrices and the screen,
//! viewport and world conversions.
use super::{
    on,
    props::{self, P, table},
};
use crate::native::{
    Engine, R, Shared, host,
    bind::core::screen_size,
    math::f32_arg,
    world::Kind,
};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Mat4, Vec3, Vec4};

pub(crate) const CLASS_CAMERA: i32 = 20;
const C: &str = "UnityEngine.Camera";

/// Cameras that render: enabled, on an active GameObject, in a scene.
pub(crate) fn cameras(e: &Engine) -> R<Vec<i32>> {
    let w = e.world()?;
    let mut out: Vec<(f32, i32)> = Vec::new();
    for &id in &w.order {
        let Some(o) = w.objects.get(&id) else { continue };
        if o.class != CLASS_CAMERA {
            continue;
        }
        let Kind::Component(c) = &o.kind else { continue };
        if !c.enabled || !w.active_in_hierarchy(c.go) || w.go(c.go).is_ok_and(|g| g.scene == crate::native::loader::ASSET_SCENE) {
            continue;
        }
        let depth = props::floats(props::field(&c.fields, "m_Depth"), 1).map_or_else(
            || match c.fields.get("m_Depth") {
                Some(crate::managed::Value::Float(f)) => *f as f32,
                _ => 0.0,
            },
            |v| v[0],
        );
        out.push((depth, id));
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(out.into_iter().map(|(_, id)| id).collect())
}

pub(crate) struct View {
    pub world_to_camera: Mat4,
    pub projection: Mat4,
    /// Pixel rect x, y, width, height (origin bottom-left).
    pub pixel: [f32; 4],
}

/// Render to the camera's own target. Preserve the previous color when its
/// clear flags request depth only or no clear.
pub(crate) fn render_target(e: &Engine, vm: &mut Runtime, camera: i32) -> R<()> {
    let Some(target) = props::object_id(e, vm, camera, "m_TargetTexture")? else {return Ok(())};
    let flags = props::get_num(e, camera, "m_ClearFlags", 1.)? as i32;
    if flags == 2 {
        let c = props::get_floats(e, camera, "m_BackGroundColor", &[0.19, 0.3, 0.47, 0.])?;
        super::rendertexture::clear_color(e, target, [c[0], c[1], c[2], c[3]])?;
    }
    super::graphics::render_meshes_to_target(e, vm, camera, target, flags)
}

pub(crate) fn view(e: &Engine, id: i32) -> R<View> {
    let screen = screen_size(e);
    let rect = props::get_floats(e, id, "m_NormalizedViewPortRect", &[0.0, 0.0, 1.0, 1.0])?;
    let pixel = [rect[0] * screen.x, rect[1] * screen.y, rect[2] * screen.x, rect[3] * screen.y];
    view_in(e, id, pixel)
}

pub(super) fn view_in(e: &Engine, id: i32, pixel: [f32; 4]) -> R<View> {
    let (f, _) = props::component_fields(e, id)?;
    let custom = |name: &str| props::floats(props::field(&f, name), 16).map(|c| Mat4::from_cols_slice(&c[..16]));
    let go = e.world()?.owner(id)?;
    let world_to_camera = match custom("crysirror.worldToCamera") {
        Some(m) => m,
        None => {
            let w = e.world()?;
            let tr = w.transform_of(go)?;
            let pos = w.world_position(tr)?;
            let rot = w.world_rotation(tr)?;
            Mat4::from_scale(Vec3::new(1.0, 1.0, -1.0)) * Mat4::from_rotation_translation(rot, pos).inverse()
        }
    };
    let projection = match custom("crysirror.projection") {
        Some(m) => m,
        None => {
            let near = props::get_num(e, id, "near clip plane", 0.3)? as f32;
            let far = props::get_num(e, id, "far clip plane", 1000.0)? as f32;
            let aspect = props::get_num(e, id, "crysirror.aspect", f64::from(pixel[2] / pixel[3].max(1.0)))? as f32;
            if props::get_num(e, id, "orthographic", 0.0)? != 0.0 {
                let size = props::get_num(e, id, "orthographic size", 5.0)? as f32;
                Mat4::orthographic_rh_gl(-size * aspect, size * aspect, -size, size, near, far)
            } else {
                let fov = props::get_num(e, id, "field of view", 60.0)? as f32;
                Mat4::perspective_rh_gl(fov.to_radians(), aspect, near, far)
            }
        }
    };
    Ok(View { world_to_camera, projection, pixel })
}

impl View {
    pub fn world_to_screen(&self, p: Vec3) -> Vec3 {
        let clip = self.projection * self.world_to_camera * p.extend(1.0);
        let w = if clip.w.abs() < 1e-12 { 1e-12 } else { clip.w };
        let ndc = clip.truncate() / w;
        let depth = -(self.world_to_camera * p.extend(1.0)).z;
        Vec3::new(self.pixel[0] + (ndc.x + 1.0) * 0.5 * self.pixel[2], self.pixel[1] + (ndc.y + 1.0) * 0.5 * self.pixel[3], depth)
    }
    pub fn screen_to_world(&self, s: Vec3) -> Vec3 {
        let ndc_x = (s.x - self.pixel[0]) / self.pixel[2] * 2.0 - 1.0;
        let ndc_y = (s.y - self.pixel[1]) / self.pixel[3] * 2.0 - 1.0;
        // A camera-space point at distance z along the view direction.
        let inv = self.projection.inverse();
        let near = inv * Vec4::new(ndc_x, ndc_y, -1.0, 1.0);
        let far = inv * Vec4::new(ndc_x, ndc_y, 1.0, 1.0);
        let (near, far) = (near.truncate() / near.w, far.truncate() / far.w);
        let dir = far - near;
        let t = if dir.z.abs() < 1e-12 { 0.0 } else { (-s.z - near.z) / dir.z };
        let cam = near + dir * t;
        self.world_to_camera.inverse().transform_point3(cam)
    }
}

#[path = "camera/remaining.rs"]
mod remaining;

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    table(vm, e, C, &[
        ("fieldOfView", "field of view", P::Float(60.0)),
        ("nearClipPlane", "near clip plane", P::Float(0.3)),
        ("farClipPlane", "far clip plane", P::Float(1000.0)),
        ("depth", "m_Depth", P::Float(0.0)),
        ("orthographic", "orthographic", P::Bool(false)),
        ("orthographicSize", "orthographic size", P::Float(5.0)),
        ("cullingMask", "m_CullingMask", P::Mask(-1)),
        ("clearFlags", "m_ClearFlags", P::Int(1)),
        ("backgroundColor", "m_BackGroundColor", P::Color([0.19, 0.3, 0.47, 0.0])),
        ("rect", "m_NormalizedViewPortRect", P::Rect([0.0, 0.0, 1.0, 1.0])),
        ("renderingPath", "m_RenderingPath", P::Int(-1)),
        ("actualRenderingPath", "m_RenderingPath", P::Int(1)),
        ("targetTexture", "m_TargetTexture", P::Object),
        ("targetDisplay", "m_TargetDisplay", P::Int(0)),
        ("allowHDR", "m_HDR", P::Bool(false)),
        ("allowMSAA", "m_AllowMSAA", P::Bool(true)),
        ("useOcclusionCulling", "m_OcclusionCulling", P::Bool(true)),
        ("depthTextureMode", "crysirror.depthTextureMode", P::Int(0)),
        ("usePhysicalProperties", "m_projectionMatrixMode", P::Bool(false)),
        ("lensShift", "m_LensShift", P::Vec2([0.0, 0.0])),
        ("sensorSize", "m_SensorSize", P::Vec2([36.0, 24.0])),
        ("stereoTargetEye", "m_StereoTargetEye", P::Int(3)),
        ("eventMask", "crysirror.eventMask", P::Mask(-1)),
        ("layerCullSpherical", "crysirror.layerCullSpherical", P::Bool(false)),
        ("forceIntoRenderTexture", "m_ForceIntoRT", P::Bool(false)),
        ("useJitteredProjectionMatrixForTransparentRendering", "crysirror.jitter", P::Bool(true)),
        ("opaqueSortMode", "crysirror.opaqueSortMode", P::Int(0)),
        ("transparencySortMode", "crysirror.transparencySortMode", P::Int(0)),
        ("cameraType", "crysirror.cameraType", P::Int(1)),
    ]);
    on(vm, e, C, &["get_main"], 0, true, |e, _, _| {
        let all = cameras(e)?;
        let w = e.world()?;
        let main = all.into_iter().find(|&c| w.owner(c).ok().and_then(|g| w.go(g).ok()).is_some_and(|g| g.tag == "MainCamera"));
        Ok(Some(w.wrapper_opt(main)))
    });
    on(vm, e, C, &["get_current"], 0, true, |_, _, _| Ok(Some(Value::Null)));
    on(vm, e, C, &["GetAllCamerasCount", "get_allCamerasCount"], 0, true, |e, _, _| Ok(Some(Value::I32(cameras(e)?.len() as i32))));
    on(vm, e, C, &["GetAllCamerasImpl", "GetAllCameras"], 1, true, |e, vm, a| {
        let all = cameras(e)?;
        let wrappers: Vec<Value> = { let w = e.world()?; all.iter().filter_map(|&c| w.wrapper(c).ok()).collect() };
        let crysirror_dotnet::clr::value::ObjectData::Array { elements, .. } = vm.heap.get_mut(a[0].as_object()?)? else {
            return Err(crate::native::host("cameras array"));
        };
        let n = wrappers.len().min(elements.len());
        elements.write_range(0, &wrappers[..n])?;
        Ok(Some(Value::I32(n as i32)))
    });
    on(vm, e, C, &["get_allCameras"], 0, true, |e, vm, _| {
        let all = cameras(e)?;
        let wrappers: Vec<Value> = { let w = e.world()?; all.iter().filter_map(|&c| w.wrapper(c).ok()).collect() };
        let ty = e.managed_type(vm, C)?;
        Ok(Some(Value::Object(vm.new_array(ty, wrappers)?)))
    });
    on(vm, e, C, &["get_pixelWidth", "get_scaledPixelWidth"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(view(e, id)?.pixel[2].round() as i32)))
    });
    on(vm, e, C, &["get_pixelHeight", "get_scaledPixelHeight"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(view(e, id)?.pixel[3].round() as i32)))
    });
    on(vm, e, C, &["INTERNAL_get_pixelRect", "get_pixelRect_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let p = view(e, id)?.pixel;
        e.layouts.put_rect(vm, &a[1], p)?;
        Ok(None)
    });
    on(vm, e, C, &["INTERNAL_set_pixelRect", "set_pixelRect_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let r = e.layouts.rect(vm, &a[1])?;
        let s = screen_size(e);
        let n = vec![r[0] / s.x, r[1] / s.y, r[2] / s.x, r[3] / s.y];
        props::update_fields(e, id, |f| props::set_field(f, "m_NormalizedViewPortRect", crate::managed::Value::Floats(n)))?;
        Ok(None)
    });
    on(vm, e, C, &["get_aspect"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let v = view(e, id)?;
        let aspect = props::get_num(e, id, "crysirror.aspect", f64::from(v.pixel[2] / v.pixel[3].max(1.0)))?;
        Ok(Some(Value::F32(aspect as f32)))
    });
    on(vm, e, C, &["set_aspect"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let v = f32_arg(&a[1])?;
        props::update_fields(e, id, |f| props::set_field(f, "crysirror.aspect", crate::managed::Value::Float(f64::from(v))))?;
        Ok(None)
    });
    on(vm, e, C, &["ResetAspect"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        props::update_fields(e, id, |f| f.0.retain(|(n, _)| n != "crysirror.aspect"))?;
        Ok(None)
    });
    for (names, which) in [
        (&["INTERNAL_get_worldToCameraMatrix", "get_worldToCameraMatrix_Injected"][..], 0),
        (&["INTERNAL_get_projectionMatrix", "get_projectionMatrix_Injected", "get_nonJitteredProjectionMatrix_Injected", "INTERNAL_get_nonJitteredProjectionMatrix"], 1),
        (&["INTERNAL_get_cameraToWorldMatrix", "get_cameraToWorldMatrix_Injected"], 2),
        (&["get_cullingMatrix_Injected"], 3),
    ] {
        on(vm, e, C, names, 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let v = view(e, id)?;
            let m = match which {
                0 => v.world_to_camera,
                1 => v.projection,
                2 => v.world_to_camera.inverse(),
                _ => {
                    let (f, _) = props::component_fields(e, id)?;
                    props::floats(props::field(&f, "crysirror.culling"), 16).map_or(v.projection * v.world_to_camera, |c| Mat4::from_cols_slice(&c[..16]))
                }
            };
            e.layouts.put_mat4(vm, &a[1], m)?;
            Ok(None)
        });
    }
    for (names, key) in [
        (&["INTERNAL_set_worldToCameraMatrix", "set_worldToCameraMatrix_Injected"][..], "crysirror.worldToCamera"),
        (&["INTERNAL_set_projectionMatrix", "set_projectionMatrix_Injected"], "crysirror.projection"),
    ] {
        on(vm, e, C, names, 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let m = e.layouts.mat4(vm, &a[1])?;
            props::update_fields(e, id, |f| props::set_field(f, key, crate::managed::Value::Floats(m.to_cols_array().to_vec())))?;
            Ok(None)
        });
    }
    for names in [&["ResetWorldToCameraMatrix", "INTERNAL_CALL_ResetWorldToCameraMatrix"][..], &["ResetProjectionMatrix", "INTERNAL_CALL_ResetProjectionMatrix"]] {
        let key = if names[0].contains("World") { "crysirror.worldToCamera" } else { "crysirror.projection" };
        let reset = move |e: &Engine, a: &[Value]| -> R<Option<Value>> {
            let id = e.world()?.id(&a[0])?;
            props::update_fields(e, id, |f| f.0.retain(|(n, _)| n != key))?;
            Ok(None)
        };
        on(vm, e, C, &names[..1], 0, false, move |e, _, a| reset(e, a));
        on(vm, e, C, &names[1..], 1, true, move |e, _, a| reset(e, a));
    }
    on(vm, e, C, &["set_cullingMatrix_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let m = e.layouts.mat4(vm, &a[1])?;
        props::update_fields(e, id, |f| props::set_field(f, "crysirror.culling", crate::managed::Value::Floats(m.to_cols_array().to_vec())))?;
        Ok(None)
    });
    on(vm, e, C, &["ResetCullingMatrix"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        props::update_fields(e, id, |f| f.0.retain(|(n, _)| n != "crysirror.culling"))?;
        Ok(None)
    });
    // Camera-space frustum corners at distance z (+z forward): bottom-left,
    // top-left, top-right, bottom-right of the viewport rectangle.
    on(vm, e, C, &["CalculateFrustumCornersInternal_Injected"], 4, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let r = e.layouts.rect(vm, &a[1])?;
        let z = f32_arg(&a[2])?;
        let inv = view(e, id)?.projection.inverse();
        let corner = |x: f32, y: f32| {
            let (nx, ny) = (x * 2.0 - 1.0, y * 2.0 - 1.0);
            let near = inv * Vec4::new(nx, ny, -1.0, 1.0);
            let far = inv * Vec4::new(nx, ny, 1.0, 1.0);
            let (near, far) = (near.truncate() / near.w, far.truncate() / far.w);
            let dir = far - near;
            let t = if dir.z.abs() < 1e-12 { 0.0 } else { (-z - near.z) / dir.z };
            let p = near + dir * t;
            Vec3::new(p.x, p.y, -p.z)
        };
        let corners = [corner(r[0], r[1]), corner(r[0], r[1] + r[3]), corner(r[0] + r[2], r[1] + r[3]), corner(r[0] + r[2], r[1])];
        let out = match &a[4] {
            Value::ByRef(b) => vm.read_byref(b)?,
            v => v.clone(),
        };
        if out.is_null() {
            return Err(host("CalculateFrustumCorners requires a Vector3[4] buffer"));
        }
        let array = out.as_object()?;
        for (index, c) in corners.into_iter().enumerate() {
            let v = e.layouts.new_vec3(vm, c)?;
            vm.write_byref(&crysirror_dotnet::clr::value::ManagedByRef::ArrayElement { array, index }, v)?;
        }
        Ok(None)
    });
    // Without an XR device each eye is the mono camera offset by half the
    // stereo separation along the camera x axis.
    on(vm, e, C, &["GetStereoViewMatrix_Injected"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let sep = props::get_num(e, id, "m_StereoSeparation", 0.022)? as f32;
        let side = if a[1].as_i32()? == 0 { 0.5 } else { -0.5 };
        let m = Mat4::from_translation(Vec3::new(sep * side, 0.0, 0.0)) * view(e, id)?.world_to_camera;
        e.layouts.put_mat4(vm, &a[2], m)?;
        Ok(None)
    });
    on(vm, e, C, &["GetStereoProjectionMatrix_Injected"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let m = view(e, id)?.projection;
        e.layouts.put_mat4(vm, &a[2], m)?;
        Ok(None)
    });
    // Oblique near plane (Lengyel) from a camera-space clip plane.
    on(vm, e, C, &["INTERNAL_CALL_CalculateObliqueMatrix"], 3, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let plane = e.layouts.vec4(vm, &a[1])?;
        let mut m = view(e, id)?.projection;
        let q = m.inverse() * Vec4::new(plane.x.signum(), plane.y.signum(), 1.0, 1.0);
        let c = plane * (2.0 / plane.dot(q));
        let row3 = Vec4::new(m.x_axis.w, m.y_axis.w, m.z_axis.w, m.w_axis.w);
        let row2 = c - row3;
        m.x_axis.z = row2.x;
        m.y_axis.z = row2.y;
        m.z_axis.z = row2.z;
        m.w_axis.z = row2.w;
        e.layouts.put_mat4(vm, &a[2], m)?;
        Ok(None)
    });
    on(vm, e, C, &["INTERNAL_set_nonJitteredProjectionMatrix", "set_nonJitteredProjectionMatrix_Injected"], 1, false, |_, _, _| Ok(None));
    type Conv = fn(&View, Vec3) -> Vec3;
    let convs: [(&str, Conv); 6] = [
        ("WorldToScreenPoint", |v, p| v.world_to_screen(p)),
        ("ScreenToWorldPoint", |v, p| v.screen_to_world(p)),
        ("WorldToViewportPoint", |v, p| {
            let s = v.world_to_screen(p);
            Vec3::new((s.x - v.pixel[0]) / v.pixel[2], (s.y - v.pixel[1]) / v.pixel[3], s.z)
        }),
        ("ViewportToWorldPoint", |v, p| v.screen_to_world(Vec3::new(v.pixel[0] + p.x * v.pixel[2], v.pixel[1] + p.y * v.pixel[3], p.z))),
        ("ScreenToViewportPoint", |v, p| Vec3::new((p.x - v.pixel[0]) / v.pixel[2], (p.y - v.pixel[1]) / v.pixel[3], p.z)),
        ("ViewportToScreenPoint", |v, p| Vec3::new(v.pixel[0] + p.x * v.pixel[2], v.pixel[1] + p.y * v.pixel[3], p.z)),
    ];
    for (name, f) in convs {
        let run = move |e: &Engine, vm: &mut Runtime, this: &Value, p: &Value, out: &Value| -> R<Option<Value>> {
            let id = e.world()?.id(this)?;
            let v = view(e, id)?;
            let p = e.layouts.vec3(vm, p)?;
            e.layouts.put_vec3(vm, out, f(&v, p))?;
            Ok(None)
        };
        let injected: &'static str = Box::leak(format!("{name}_Injected").into_boxed_str());
        let legacy: &'static str = Box::leak(format!("INTERNAL_CALL_{name}").into_boxed_str());
        on(vm, e, C, &[injected], 2, false, move |e, vm, a| run(e, vm, &a[0], &a[1], &a[2]));
        on(vm, e, C, &[injected], 3, false, move |e, vm, a| run(e, vm, &a[0], &a[1], &a[3]));
        on(vm, e, C, &[legacy], 3, true, move |e, vm, a| run(e, vm, &a[0], &a[1], &a[2]));
    }
    let ray = |e: &Engine, vm: &mut Runtime, this: &Value, p: &Value, out: &Value, viewport: bool| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let v = view(e, id)?;
        let mut s = e.layouts.vec3(vm, p)?;
        if viewport {
            s = Vec3::new(v.pixel[0] + s.x * v.pixel[2], v.pixel[1] + s.y * v.pixel[3], s.z);
        }
        let near = props::get_num(e, id, "near clip plane", 0.3)? as f32;
        let origin = v.screen_to_world(Vec3::new(s.x, s.y, near));
        let far = v.screen_to_world(Vec3::new(s.x, s.y, near + 1.0));
        let dir = (far - origin).normalize_or_zero();
        let o = e.layouts.new_vec3(vm, origin)?;
        let d = e.layouts.new_vec3(vm, dir)?;
        let layout = e.layouts.get(vm, "UnityEngine.Ray")?;
        let mut r = crysirror_dotnet::clr::value::StructValue::new(layout.ty.clone());
        for (f, val) in layout.fields.iter().zip([o, d]) {
            r.fields.insert(f.clone(), val);
        }
        crate::native::math::put(vm, out, Value::Struct(Box::new(r)))?;
        Ok(None)
    };
    on(vm, e, C, &["ScreenPointToRay_Injected"], 2, false, move |e, vm, a| ray(e, vm, &a[0], &a[1], &a[2], false));
    on(vm, e, C, &["ScreenPointToRay_Injected"], 3, false, move |e, vm, a| ray(e, vm, &a[0], &a[1], &a[3], false));
    on(vm, e, C, &["INTERNAL_CALL_ScreenPointToRay"], 3, true, move |e, vm, a| ray(e, vm, &a[0], &a[1], &a[2], false));
    on(vm, e, C, &["ViewportPointToRay_Injected"], 2, false, move |e, vm, a| ray(e, vm, &a[0], &a[1], &a[2], true));
    on(vm, e, C, &["ViewportPointToRay_Injected"], 3, false, move |e, vm, a| ray(e, vm, &a[0], &a[1], &a[3], true));
    on(vm, e, C, &["INTERNAL_CALL_ViewportPointToRay"], 3, true, move |e, vm, a| ray(e, vm, &a[0], &a[1], &a[2], true));
    on(vm, e, C, &["Render"], 0, false, |e, vm, a| {
        let camera = e.world()?.id(&a[0])?;
        render_target(e, vm, camera)?;
        Ok(None)
    });
    for (name, arity) in [("AddCommandBuffer", 2), ("AddCommandBufferImpl", 2), ("RemoveCommandBuffer", 2), ("RemoveCommandBufferImpl", 2), ("RemoveCommandBuffers", 1), ("RemoveAllCommandBuffers", 0), ("RenderWithShader", 2), ("SetReplacementShader", 2), ("ResetReplacementShader", 0), ("SetTargetBuffersImpl_Injected", 2), ("SetTargetBuffersMRTImpl_Injected", 2)] {
        on(vm, e, C, &[name], arity, false, |_, _, _| Ok(None));
    }
    on(vm, e, C, &["get_commandBufferCount"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, C, &["GetCommandBuffers"], 1, false, |e, vm, _| {
        let ty = e.managed_type(vm, "UnityEngine.Rendering.CommandBuffer")?;
        Ok(Some(Value::Object(vm.new_array(ty, Vec::new())?)))
    });
    on(vm, e, C, &["CopyFrom"], 1, false, |e, _, a| {
        let (src, dst) = { let w = e.world()?; (w.id(&a[1])?, w.id(&a[0])?) };
        let (f, _) = props::component_fields(e, src)?;
        props::update_fields(e, dst, |d| *d = f)?;
        Ok(None)
    });
    on(vm, e, C, &["get_stereoEnabled"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, C, &["get_stereoActiveEye"], 0, false, |_, _, _| Ok(Some(Value::I32(2))));
    on(vm, e, C, &["CalculateObliqueMatrix_Injected", "INTERNAL_CALL_CalculateObliqueMatrix"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let m = view(e, id)?.projection;
        e.layouts.put_mat4(vm, &a[2], m)?;
        Ok(None)
    });
    remaining::install(vm, e);
}
