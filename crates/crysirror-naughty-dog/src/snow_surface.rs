// SPDX-License-Identifier: MPL-2.0
//! The installed ground-print definition and the material's actual samplers.
//! Do not reuse the ordinary particle sprite colour/opacity heuristics.
use anyhow::{Context, Result, ensure};
use crysirror_core::service::AssetReader;
use crysirror_scene::surface_print::NormalKernel;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(crate) struct Trench { pub kernel: Arc<NormalKernel>, pub authored: [f32;3] }

pub(crate) fn load(rain: &[u8], reader:&dyn AssetReader, limit:u64) -> Result<Trench> {
    use crate::{package::Directory,mesh::Loaded,texture::VramDesc,rsx};
    let u=|i:usize| -> Result<u32> {Ok(u32::from_be_bytes(rain.get(i..i+4).context("ground print offset")?.try_into()?))};
    let root=u(16)? as usize;
    let mut table=None;
    for i in 0..(u(root+4)? as usize).min(256) {
        if u(root+8+8*i)?==0x181a8017 {table=Some(u(root+12+8*i)? as usize);break;}
    }
    let tab=table.context("rain-snow ground-print definition")?;
    ensure!(u(tab)?>2,"no original trench kind");
    let row=u(tab+4)? as usize+2*20;
    let name_at=u(row)? as usize;
    let bytes=rain.get(name_at..).context("ground print name")?;
    let material=std::str::from_utf8(&bytes[..bytes.iter().position(|b|*b==0).context("ground print material terminator")?])?;
    ensure!(material=="general/particles/screen-space-ground-trench-2/default" && crate::dc::sid(material)==u(row+4)?,"unrecognized kind-2 ground print");
    let authored=[f32::from_bits(u(row+8)?),f32::from_bits(u(row+12)?),f32::from_bits(u(row+16)?)];
    let dir=Directory::read(reader)?;let loaded=Loaded::read(reader,limit)?;
    let table=dir.items.iter().find(|i|i.kind=="MATERIAL_TABLE_1").context("particle material table")?.payload_offset as usize;
    let list=loaded.ptr(table+0x20)?;
    let mut record=None;
    for i in 0..loaded.u32(table+12)? as usize {
        let Ok(m)=loaded.ptr(list+i*4) else{continue};
        if loaded.u32(m+0x18)?==crate::dc::sid(material) {record=Some(m);break;}
    }
    let m=record.context("original ground trench shader absent")?;
    let mat=crate::mesh::material(&loaded,m)?;
    let data=loaded.ptr(loaded.ptr(m+0x10)?)?;let data=loaded.ptr(data+0x10)?;
    let units=rsx::sampler_units(&loaded,data)?;
    let img=|unit:u8|->Result<crysirror_image::ImageSurface>{
        let sampler=units.iter().find(|(u,_)|*u==unit).context("missing trench sampler")?.1;
        let id=*mat.samplers.get(sampler as usize).context("unbound trench sampler")?;
        for item in dir.items.iter().filter(|i|i.kind=="VRAM_DESC") {
            if let Ok(desc)=VramDesc::read(reader,item.payload_offset) && desc.id==id {
                return desc.decode(reader,dir.texture_base);
            }
        }
        anyhow::bail!("missing trench VRAM {id:#x}")
    };
    let h=img(1)?;let n=img(2)?;
    ensure!(h.width==n.width&&h.height==n.height&&h.width<=512&&h.height<=512,"ground trench map dimensions");
    // Original pass reads TEX1.y (height) and TEX2.w/y (tangent XY).
    let texels=h.rgba.chunks_exact(4).zip(n.rgba.chunks_exact(4)).map(|(a,b)|
        u32::from_le_bytes([a[1],b[3],b[1],0])).collect();
    let param=|name:&str| -> Result<f32>{Ok(rsx::material_constant(&loaded,data,name)?.context("missing trench parameter")?[0])};
    let kernel=NormalKernel{size:[h.width,h.height],texels,uv_scale:param("g_fDecalMappingScale")?,
        uv_bias:param("g_fDecalMappingOffset")?,normal_strength:param("g_fDecalNormalStrength")?,opacity:param("g_fDecalBlend")?};
    Ok(Trench{kernel:Arc::new(kernel),authored})
}
