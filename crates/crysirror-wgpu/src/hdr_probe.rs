// SPDX-License-Identifier: MPL-2.0
//! Opt-in native readback of one real frame for debugging the HDR pipeline.
//! No target usages, allocations, or GPU/CPU transfers change when disabled.
use std::{path::PathBuf, sync::OnceLock};
fn config() -> Option<&'static (PathBuf, f32)> {
    static CONFIG: OnceLock<Option<(PathBuf, f32)>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let dir = PathBuf::from(std::env::var_os("CRYSIRROR_HDR_PROBE_DIR")?);
            let time = std::env::var("CRYSIRROR_HDR_PROBE_AFTER")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0.);
            dir.is_dir().then_some((dir, time))
        })
        .as_ref()
}
/// Raw lighting lane for a single capture frame, not a postprocess grade.
pub(super) fn surface_channel(time: f32) -> f32 {
    let Some((_,after)) = config() else { return 0. };
    if time < *after { return 0. }
    static CHANNEL: OnceLock<f32> = OnceLock::new();
    *CHANNEL.get_or_init(|| match std::env::var("CRYSIRROR_HDR_PROBE_CHANNEL").as_deref() {
        Ok("albedo")=>1., Ok("sun-factors")=>2., Ok("incoming-key")=>3.,
        Ok("indirect")=>4., Ok("key-result")=>5., Ok("pre-fog")=>6.,
        Ok("owner-fog")=>7., Ok("normal")=>8., Ok("zero")=>9., Ok("world")=>10., Ok("surface-family")=>11., Ok("draw-id")=>12., _=>0.,
    })
}
pub(super) fn draw_table_dir(time:f32)->Option<&'static std::path::Path>{
    (surface_channel(time)==12.).then(||config().unwrap().0.as_path())
}
/// Capture originals with the regular materials, fog and post intact, but
/// split transparent particle radiance from the geometry it overlays.
pub(super) fn geometry_only(time: f32) -> bool {
    let Some((_,after))=config() else {return false;};
    if time < *after {return false;}
    static OMIT:OnceLock<bool>=OnceLock::new();
    *OMIT.get_or_init(||std::env::var("CRYSIRROR_HDR_PROBE_CHANNEL").as_deref()==Ok("geometry-only"))
}
pub(super) fn enabled()->bool{config().is_some()}
pub(super) fn copy_usage() -> wgpu::TextureUsages {
    if config().is_some() {
        wgpu::TextureUsages::COPY_SRC
    } else {
        wgpu::TextureUsages::empty()
    }
}
pub(super) fn record(
    d: &wgpu::Device,
    e: &mut wgpu::CommandEncoder,
    time: f32,
    views: &[(&str, &wgpu::TextureView, u32)],
) {
    let Some((dir, after)) = config() else { return };
    if time < *after {
        return;
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        for &(name, v, layer) in views {
            let t = v.texture();
            let fmt = t.format();
            let bytes = match fmt {
                wgpu::TextureFormat::Rgba16Float => 8,
                wgpu::TextureFormat::R32Float
                | wgpu::TextureFormat::Rgba8Unorm
                | wgpu::TextureFormat::Rgba8UnormSrgb
                | wgpu::TextureFormat::Bgra8Unorm
                | wgpu::TextureFormat::Bgra8UnormSrgb => 4,
                _ => continue,
            };
            eprintln!(
                "HDR probe: {name} texture={fmt:?} {}x{} time={time} usage={:?}",
                t.width(),
                t.height(),
                t.usage()
            );
            if !t.usage().contains(wgpu::TextureUsages::COPY_SRC) {
                continue;
            }
            let w = t.width();
            let h = t.height();
            let row = w * bytes;
            let stride = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
                * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
            let out = d.create_buffer(&wgpu::BufferDescriptor {
                label: Some("HDR probe"),
                size: u64::from(stride) * u64::from(h),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut source=t.as_image_copy();
            source.origin.z=layer;
            e.copy_texture_to_buffer(
                source,
                wgpu::TexelCopyBufferInfo {
                    buffer: &out,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(stride),
                        rows_per_image: Some(h),
                    },
                },
                wgpu::Extent3d {width:w,height:h,depth_or_array_layers:1},
            );
            let f = dir.join(format!("{name}-{w}x{h}-{fmt:?}.raw"));
            let keep = out.clone();
            e.map_buffer_on_submit(&out, wgpu::MapMode::Read, .., move |ok| {
                if ok.is_err() {
                    return;
                }
                let Ok(m) = keep.slice(..).get_mapped_range() else {
                    return;
                };
                let data: Vec<u8> = m
                    .chunks_exact(stride as usize)
                    .flat_map(|line| line[..row as usize].iter().copied())
                    .collect();
                if let Err(err) = std::fs::write(&f, data) {
                    eprintln!("HDR probe {f:?}: {err}")
                }
            });
        }
    });
}
