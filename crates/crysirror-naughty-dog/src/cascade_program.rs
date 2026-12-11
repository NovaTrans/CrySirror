// SPDX-License-Identifier: MPL-2.0
//! The vertical sheets are ordinary placed meshes, unlike WATER_DATA rivers.
//! Only replace a generic group after its mesh, matched program pair, and all
//! three textures are present; unrelated water/particles keep their old path.
use super::*;
use crate::{mesh::Mesh,render_settings::RenderSettings};
use glam::{Vec3,Mat4};

/// Read the waterfall owner's fixed output-stream record, not the generic
/// terrain decoder's three layer-mixing weights. This format encodes color
/// as three unsigned bytes and the RSX fetch normalizes each byte by 255.
struct OutputColour { scale:[f64;3], offset:[f64;3] }
impl OutputColour {
    fn fetch(&self,source:[f32;3])->[f32;3] {
        // Invert the fixed format's own Ice quantization; promote before
        // subtracting the large mantissa bias. RSX fetch consumes UB3.
        std::array::from_fn(|k|{
            let byte=(((f64::from(source[k])-self.offset[k])/self.scale[k]-1.)*2097152.).round();
            byte.clamp(0.,255.) as f32/255.
        })
    }
}
fn waterfall_color_format(p:&Loaded, header:usize, group:usize)->Result<OutputColour> {
    let surface=p.ptr(p.ptr(header+16)?+16*group)?;
    let format=p.ptr(p.ptr(surface+4)?+8)?;
    let count=usize::from(p.u16(format+4)?);
    ensure!(count<=16,"waterfall output attribute count");
    let item=(0..count).find(|&i| p.data.get(format+8+4*i)==Some(&0x15))
        .context("waterfall output has no vertex color")?;
    let attr=format+8+4*item;
    let binding=p.u32(p.ptr(surface+16)?+4*item)?;
    ensure!(p.data.get(attr+1)==Some(&0x53) && binding&255==0x34,
        "waterfall output color is not three normalized unsigned bytes");
    // Position (F32) and UV (F16) precede color in both recognized
    // layouts and have no scale/bias payload. Do not guess for other layouts.
    ensure!((0..item).all(|i| matches!(p.data.get(format+9+4*i),Some(0x03|0x12))),
        "unsupported attributes before waterfall output color");
    let params=format+8+4*count;
    ensure!(params+24<=format+usize::from(p.u16(format)?),"waterfall color parameter range");
    let xyz=|off|->Result<[f64;3]> {Ok([p.f32(params+off)?.into(),p.f32(params+off+4)?.into(),p.f32(params+off+8)?.into()])};
    let (scale,offset)=(xyz(0)?,xyz(12)?);
    ensure!(scale.iter().all(|x|x.is_finite() && *x!=0.) && offset.iter().all(|x|x.is_finite()),"waterfall color scale");
    Ok(OutputColour{scale,offset})
}


pub(super) fn install(
    state:&mut State, p:&Loaded, reader:&dyn AssetReader, meshes:&mut [Mesh],
    mut upload:impl FnMut(&[u8])->Result<String>,
)->Result<Vec<String>>{
    if std::env::var_os("ND_DIAG_GENERIC_WATERFALL").is_some() ||
        !meshes.iter().any(|m|m.groups.iter().any(|g|g.material.name.ends_with("/falla"))){return Ok(vec![]);}
    let t=p.directory.items.iter().find(|i|i.kind=="MATERIAL_TABLE_1").context("fall material table")?.payload_offset as usize;
    let n=p.u32(t+12)? as usize;ensure!(n<65536,"fall material count");
    let tb=p.ptr(t+32)?;let mut materials=BTreeMap::new();
    for j in 0..n {
        let m=p.ptr(tb+4*j)?;let name=p.ptr(m)?;
        let bytes=p.data.get(name..).context("fall material name bounds")?;
        let end=bytes.iter().take(1024).position(|&x|x==0).context("unterminated shader name")?;
        if let Ok(s)=std::str::from_utf8(&bytes[..end]) && s.ends_with("/falla"){materials.insert(s,m);}
    }
    let mut added=vec![];
    let mut headers=vec![];
    for item in p.directory.items.iter().filter(|i|i.kind=="PM_COLLECTION_2"){
        let a=item.payload_offset as usize;let n=p.u32(a)? as usize;
        if n==crate::mesh::COLLISION_COLLECTION{continue;}
        ensure!(n<=4096,"waterfall collection size");
        for i in 0..n{headers.push(p.ptr(p.ptr(a+4+4*i)?)?);}
    }
    ensure!(headers.len()==meshes.len(),"waterfall owners do not match collection");
    for (mesh,header) in meshes.iter_mut().zip(headers) {
        for (group_index,group) in mesh.groups.iter_mut().enumerate() {
            let Some(&m)=materials.get(group.material.name.as_str())else{continue};
            if mesh.instances.is_empty() || group.fragments.is_empty(){continue;}
            let pass=p.ptr(p.ptr(p.ptr(m+16)?)?+16)?;
            let index=p.u16(pass)? as usize;
            ensure!(index<p.u32(t+8)? as usize,"fall program index");
            let program_header=p.ptr(t+28)?+16*index;
            let (v,f)=(p.ptr(program_header+8)?,p.ptr(program_header+12)?);
            let b=f+p.u32(f+16)?as usize;
            let h=hash(p.data.get(b..b+p.u32(f)? as usize).context("fall fingerprint bounds")?);
            if !matches!(h,FP_FALL_A|FP_FALL_B){continue;}
            ensure!(p.u16(pass+32)?==0x7b80 && p.u32(pass+44)?==0x80068006 &&
                p.u32(pass+48)?==0x03020303 && p.u32(pass+52)?==0x00010303,"unsupported waterfall blend state");
            let mut tex:[String;6]=Default::default();
            let rows=p.ptr(pass+20)?;let samples=p.ptr(pass+24)?;
            for j in 0..p.u16(pass+10)? as usize {
                let r=rows+16*j;
                if p.u16(r+6)?!=0x202 {continue;}
                let slot=p.u16(r)? as usize; let idx=p.u32(r+12)?as usize;
                ensure!(slot<3 && idx<p.u16(pass+12)? as usize,"waterfall sampler");
                let sampler=samples+16*idx;let id=p.u32(p.ptr(sampler)?)?;
                ensure!(*p.data.get(sampler+13).context("fall texture control")?&0x70==0,"nonlinear fall data texture");
                if !state.images.contains_key(&id){
                    let d=p.directory.items.iter().find(|i|i.kind=="VRAM_DESC" && p.u32(i.payload_offset as usize+12).ok()==Some(id)).context("waterfall material texture")?;
                    let image=crate::texture::VramDesc::read(reader,d.payload_offset)?.decode(reader,p.directory.texture_base)?;
                    state.images.insert(id,upload(&encode_texture(&crysirror_image::encode_png(&image)?)?)?);
                }
                tex[slot]=state.images[&id].clone();
            }
            ensure!(tex[..3].iter().all(|x|!x.is_empty()),"waterfall sampler count");
            let output_colour=waterfall_color_format(p,header,group_index)?;
            let fragmented=p.ptr(header+20)?;
            let source_colors=group.fragments.clone().map(|index| {
                let source=p.ptr(fragmented+4*index)?;
                crate::mesh::source_colour(p,source,usize::try_from(p.u32(p.ptr(source+36)?)?)?)
            }).collect::<Result<Vec<_>>>()?;
            let mut bin=vec![];let mut indices=vec![];
            for inst in &mesh.instances {
                let world=Mat4::from_cols_array(inst);ensure!(world.determinant().abs()>1e-9,"fall world transform");
                let nit=world.inverse().transpose();
                for (f,colours) in mesh.fragments.get(group.fragments.clone()).context("fall fragment range")?.iter().zip(&source_colors){
                    let n=f.positions.len();
                    ensure!(n==f.normals.len() && n==f.uvs.len()&& n==f.tangents.len()&& n==colours.len(),"fall stream length mismatch");
                    let base=(bin.len()/84) as u32;
                    for j in 0..n{
                        let pos=world.transform_point3(Vec3::from_array(f.positions[j])).to_array();
                        let normal=nit.transform_vector3(Vec3::from_array(f.normals[j])).to_array();
                        let t=f.tangents[j];let tangent=nit.transform_vector3(Vec3::new(t[0],t[1],t[2])).to_array();
                        let m=output_colour.fetch(colours[j]);
                        for values in [&pos[..],&normal,&[tangent[0],tangent[1],tangent[2],t[3]],&[0.;3],&[m[0],m[1],m[2],1.],&f.uvs[j],&[0.;2]]{
                            for &v in values{bin.extend(v.to_le_bytes());}
                        }
                    }
                    for ix in f.triangles.iter().flatten(){ensure!(usize::from(*ix)<n,"fall index");indices.push(base+u32::from(*ix));}
                }
            }
            let vb=bin.len()as u32;let nv=vb/84;
            for i in indices{bin.extend(i.to_le_bytes());}
            use AttributeFormat::{Float32x2 as X2,Float32x3 as X3,Float32x4 as X4};
            let attributes=[(0,X3),(12,X3),(24,X4),(40,X3),(52,X4),(68,X2),(76,X2)].into_iter().enumerate().map(|(i,(offset,format))|Attribute{location:i as u32,offset,format}).collect();
            let mut bindings:Vec<_>=[0,1].map(|group|BindingLayout::Uniform{group,binding:0,size:17}).into();
            for binding in [1,2,3,14]{bindings.push(BindingLayout::Texture{group:1,binding,dim:TextureKind::D2,sample:TextureSample::Float})}
            for binding in [7,8]{bindings.push(BindingLayout::Sampler{group:1,binding,comparison:false})}
            let vwgsl=vertex(p,v,pass,None)?;
            let fwgsl=fragment(p,f,pass)?;
            let pkg=encode_package(&ProgramPackage{vertex:vwgsl,fragment:fwgsl,bindings,streams:vec![VertexStream{stride:84,attributes,bytes:[0,vb]}],indices:Some([vb,bin.len()as u32]),vertex_count:nv,skin:None},&bin)?;
            let package=upload(&pkg)?;
            state.draws.push(Installed{unit:0,fall:true,write_mask:7,package,tex,srgb:[false;6],entity:None});
            added.push(group.material.name.clone());
            group.fragments=0..0;
        }
    }
    Ok(added)
}

pub(super) fn uniforms(settings:RenderSettings,view:Mat4)->Vec<u32>{
    let rgb=|a:[f32;3]|[a[0],a[1],a[2],1.];
    let s=settings;let f=s.fog;let d=f.distance_range;let h=f.height_range;
    let div=|v:f32| if v.abs()>0.00001{1./v} else {0.};
    let z=view.transpose().z_axis;
    let density=if f.multiplier>=1.{f.density}else{0.};
    [
     rgb(s.particle_tint),rgb(Vec3::from_array(s.sun_direction).normalize_or_zero().to_array()),
     rgb(crate::adapter::material_key_radiance(s.sun_colour,s.sun_intensity)),
     rgb(s.particle_ambient),rgb(s.particle_light_scale),
     [-0.2,0.2*s.sun_shadow_end,0.,0.],(-z).to_array(),
     [div(d),-f.distance_start*div(d),-div(h),1.+f.height_start*div(h)],
     [0.,0.,-div(f.noise_floor_range),1.+f.noise_floor_start*div(f.noise_floor_range)],
     [density,1.-density,0.,0.],rgb(f.colour)
    ].into_iter().flatten().map(f32::to_bits).collect()
}
