//! Projected mesh part programs: varyings, the frame's layer depth buffer
//! and its absence in render targets; no native game resources.
use crysirror_core::state::ClientId;
use crysirror_runtime::Runtime;
use crysirror_scene::ServiceBatch;
use crysirror_wgpu::{Gpu, Renderer};
use serde_json::{Value, json};
use std::sync::Arc;

const PROGRAM: &str = "varying vec4 v_C; uniform sampler2D T; void main() { gl_FragColor = v_C * texture2D(T, vec2(0.5)); }";

/// A full-canvas quad at projected depth `z` with a constant colour varying.
fn part(z: f32, color: [f32; 4], depth: bool) -> Value {
    let v = |x: f32, y: f32| json!({"position": [x, y, z, 1.0], "uv": [0.0, 0.0], "color": [1.0, 1.0, 1.0, 1.0], "varyings": [color]});
    json!({
        "vertices": [v(0., 0.), v(16., 0.), v(16., 4.), v(0., 4.)],
        "indices": [0, 1, 2, 0, 2, 3],
        "program": {"glsl": PROGRAM, "varyings": ["v_C"], "images": [{"asset": null}]},
        "depth_test": depth,
        "depth_write": depth,
    })
}
fn mesh(id: u32, parts: Vec<Value>) -> Value {
    json!({"op": "put", "layer": {"id": id, "rect": [0, 0, 16, 4], "paint": {"kind": "projected_mesh", "frame": {"size": [16.0, 4.0], "parts": parts}}}})
}

#[test]
#[ignore = "requires an actual wgpu adapter; execute explicitly"]
fn part_programs_test_depth_only_in_the_frame() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("assets")).unwrap();
    let file = dir.path().join("project.json");
    std::fs::write(&file, serde_json::to_vec(&json!({"schema":2,"name":"mesh-programs","content_revision":"1","canvas":[16,4],"assets":"assets","clients":[{"name":"app","adapter":"crysirror-script-v1","game":"fixture"}]})).unwrap()).unwrap();
    let mut rt = Runtime::load(&file, &dir.path().join("state")).unwrap();
    rt.tick(0, Default::default()).unwrap();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    let mut capture = |rt: &mut Runtime, batch: Value| {
        let batch: ServiceBatch = serde_json::from_value(batch).unwrap();
        rt.host.engine.submit(ClientId(1), &batch).unwrap();
        renderer.set_engine_frame(rt.host.engine.frame([16, 4]).unwrap()).unwrap();
        renderer.capture(&rt.host.scene, &mut rt.assets, [16, 4], [0; 4]).unwrap().get_pixel(8, 2).0
    };
    let (red, green) = ([1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0]);
    // Near red first, far green second.
    let tested = capture(&mut rt, json!({"layers": [mesh(1, vec![part(0.2, red, true), part(0.8, green, true)])]}));
    assert!(tested[0] > 250 && tested[1] < 5, "the far part passed the depth test: {tested:?}");
    let untested = capture(&mut rt, json!({"layers": [mesh(1, vec![part(0.2, red, false), part(0.8, green, false)])]}));
    assert!(untested[1] > 250 && untested[0] < 5, "drawing order without depth: {untested:?}");
    // The depth buffer is cleared each frame: a far part alone draws.
    let alone = capture(&mut rt, json!({"layers": [mesh(1, vec![part(0.8, green, true)])]}));
    assert!(alone[1] > 250, "stale depth: {alone:?}");
    // Inside a render target there is no depth buffer.
    let routed = capture(
        &mut rt,
        json!({"layers": [
            {"op": "put", "layer": {"id": 2, "rect": [0, 0, 16, 4], "paint": {"kind": "solid", "color": [0, 0, 0, 0]}}},
            {"op": "create_render_target", "id": 2, "spec": {"size": [16, 4], "clear": [0, 0, 0, 0]}},
            mesh(1, vec![part(0.2, red, true), part(0.8, green, true)]),
            {"op": "set_output", "id": 1, "target": 2},
        ]}),
    );
    assert!(routed[1] > 250 && routed[0] < 5, "a render target part was depth tested: {routed:?}");
}
