// SPDX-License-Identifier: MPL-2.0
//! A destination-reading mesh part only needs the pixels under its clipped bounds.
use wgpu::{Extent3d, Origin3d, TextureUsages};

pub(super) use crysirror_puppet::BackdropRegion as Region;

pub(super) struct Backdrop {
    texture: wgpu::Texture,
    pub bind: wgpu::BindGroup,
}

impl Backdrop {
    pub fn prepare(
        slot: &mut Option<Self>,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        format: wgpu::TextureFormat,
        extent: [u32; 2],
    ) {
        if extent.contains(&0) {
            return;
        }
        let current = slot
            .as_ref()
            .map_or([0; 2], |s| [s.texture.width(), s.texture.height()]);
        if extent[0] <= current[0] && extent[1] <= current[1] {
            return;
        }
        let [width, height] = [0, 1].map(|i| extent[i].max(current[i]).next_multiple_of(16));
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("puppet blend backdrop"),
            size: Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("puppet blend backdrop"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        *slot = Some(Self { texture, bind });
    }

    pub fn capture(&self, enc: &mut wgpu::CommandEncoder, source: &wgpu::Texture, region: &Region) {
        let mut src = source.as_image_copy();
        src.origin = Origin3d {
            x: region.origin[0],
            y: region.origin[1],
            z: 0,
        };
        enc.copy_texture_to_texture(
            src,
            self.texture.as_image_copy(),
            Extent3d {
                width: region.extent[0],
                height: region.extent[1],
                depth_or_array_layers: 1,
            },
        );
    }
}
