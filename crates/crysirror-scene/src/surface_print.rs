// SPDX-License-Identifier: MPL-2.0
//! Receiver-space detail normals. Original albedo and lighting are untouched.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NormalKernel {
    pub size: [u32; 2],
    /// One texel: height, tangent X and tangent Y in the low three bytes.
    pub texels: Vec<u32>,
    pub uv_scale: f32,
    pub uv_bias: f32,
    pub normal_strength: f32,
    pub opacity: f32,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stamp {
    pub center: [f32; 3],
    /// World-space forward X/Z; the perpendicular defines local U.
    pub forward: [f32; 2],
    pub half_extents: [f32; 3],
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectedNormals {
    pub kernel: Arc<NormalKernel>,
    pub stamps: Vec<Stamp>,
}
impl ProjectedNormals {
    pub fn validate(&self) -> Result<()> {
        let k = &self.kernel;
        ensure!(k.size.iter().all(|v| (1..=512).contains(v)) &&
            k.texels.len()==k.size[0] as usize*k.size[1] as usize &&
            [k.uv_scale,k.uv_bias,k.normal_strength,k.opacity].iter().all(|v| v.is_finite()) &&
            (0.0..=1.0).contains(&k.opacity) && self.stamps.len()<=2560, "invalid projected normal field");
        for s in &self.stamps {
            ensure!(s.center.iter().all(|v| v.is_finite() && v.abs()<=1e6) &&
                s.half_extents.iter().all(|v| v.is_finite() && *v>0. && *v<=2.) &&
                (s.forward[0]*s.forward[0]+s.forward[1]*s.forward[1]-1.).abs()<0.005, "invalid projected normal print");
        }
        Ok(())
    }
    /// GPU record table plus a two-metre X/Z spatial hash. A footprint is
    /// indexed into every touched bin, not cropped to a camera-centred box.
    pub fn gpu_words(&self) -> Vec<u32> {
        let mut bins = vec![Vec::<u32>::new(); 1024];
        let mut words=vec![0; 16+2*bins.len()];
        let k=&self.kernel;
        words[0]=self.stamps.len() as u32; words[1]=k.size[0]; words[2]=k.size[1];
        words[4]=k.uv_scale.to_bits(); words[5]=k.uv_bias.to_bits();
        words[6]=k.normal_strength.to_bits(); words[7]=k.opacity.to_bits();
        words[8]=words.len() as u32;
        for (i,s) in self.stamps.iter().enumerate() {
            for v in s.center.iter().chain(s.forward.iter()).chain(s.half_extents.iter()) { words.push(v.to_bits()); }
            let [x,_,z]=s.center; let [a,b]=s.forward;
            let dx=b.abs()*s.half_extents[0]+a.abs()*s.half_extents[2];
            let dz=a.abs()*s.half_extents[0]+b.abs()*s.half_extents[2];
            for cz in ((z-dz)/2.).floor() as i32..=((z+dz)/2.).floor() as i32 {
                for cx in ((x-dx)/2.).floor() as i32..=((x+dx)/2.).floor() as i32 {
                    let ix=(((cx as u32).wrapping_mul(73856093) ^ (cz as u32).wrapping_mul(19349663)) & 1023) as usize;
                    if bins[ix].last()!=Some(&(i as u32)) {bins[ix].push(i as u32);}
                }
            }
        }
        for (i,indices) in bins.iter().enumerate() { words[16+2*i]=words.len() as u32; words[17+2*i]=indices.len() as u32; words.extend(indices); }
        words[3]=words.len() as u32; words.extend(&k.texels);
        words
    }
}
