// SPDX-License-Identifier: MPL-2.0
// Screen-space sun shadow mask: the visibility the PBR stage applies
// (`mix(1, sun_shadow, strength)`) at each prepass depth pixel, in red.
// Rows are stored bottom first (row 0 = bottom of the screen), the layout
// of render textures that Direct3D-convention programs address through
// clip-space screen positions. Appended to the PBR color module, whose
// group 0 bindings it reads.
struct MaskOut {
    @builtin(position) clip: vec4<f32>,
};
@vertex
fn vs_shadow_mask(@builtin(vertex_index) i: u32) -> MaskOut {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var o: MaskOut;
    o.clip = vec4<f32>(p * 2.0 - vec2<f32>(1.0), 0.0, 1.0);
    return o;
}

fn mask_world(px: vec2<i32>, size: vec2<i32>) -> vec4<f32> {
    let q = clamp(px, vec2<i32>(0), size - vec2<i32>(1));
    let d = textureLoad(opaque_depth, q, 0);
    let uv = (vec2<f32>(q) + vec2<f32>(0.5)) / vec2<f32>(size);
    let h = frame.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    return vec4<f32>(h.xyz / h.w, d);
}

@fragment
fn fs_shadow_mask(i: MaskOut) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(opaque_depth));
    let px = vec2<i32>(i32(i.clip.x), size.y - 1 - i32(i.clip.y));
    let c = mask_world(px, size);
    if c.w >= 1.0 || frame.sun_color.w <= 0.0 {
        return vec4<f32>(1.0);
    }
    // Geometric normal from the neighbour on the side with the smaller
    // depth step (no normal target covers program draws).
    let r = mask_world(px + vec2<i32>(1, 0), size);
    let l = mask_world(px - vec2<i32>(1, 0), size);
    let u = mask_world(px - vec2<i32>(0, 1), size);
    let b = mask_world(px + vec2<i32>(0, 1), size);
    let dx = select(c.xyz - l.xyz, r.xyz - c.xyz, abs(r.w - c.w) < abs(c.w - l.w));
    let dy = select(c.xyz - u.xyz, b.xyz - c.xyz, abs(b.w - c.w) < abs(c.w - u.w));
    var n = normalize(cross(dx, dy));
    if dot(n, frame.camera_pos.xyz - c.xyz) < 0.0 {
        n = -n;
    }
    let nl = max(dot(n, normalize(-frame.sun_dir.xyz)), 0.0);
    let s = mix(1.0, sun_shadow(c.xyz, nl, vec2<f32>(px) + vec2<f32>(0.5)), frame.sun_color.w);
    return vec4<f32>(s, s, s, 1.0);
}
