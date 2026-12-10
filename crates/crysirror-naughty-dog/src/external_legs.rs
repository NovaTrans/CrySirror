// SPDX-License-Identifier: MPL-2.0
//! "By others" describes the *ray receiver's drawables*. This is not
//! an enable switch on that character's own hip/knee animation. The
//! drawable test is at BCAS20097 0xcd618; 0x45458 issues two foot rays.
use crate::mesh::Mesh;
use glam::{Mat4,Quat,Vec3};
use std::sync::Arc;

struct Fragment { points:Vec<Vec3>, weights:Vec<([u16;4],[f32;4])>, triangles:Vec<[u16;3]> }
pub(crate) struct Surface {fragments:Vec<Fragment>,joint_bounds:Vec<Option<(Vec3,Vec3)>>}
impl Surface {
    pub(crate) fn read(meshes:&[Mesh],inv:&[Mat4])->Self{
        let mut joint_bounds:Vec<Option<(Vec3,Vec3)>>=vec![None;inv.len()];
        let mut fragments=vec![];
        for mesh in meshes {
            for f in &mesh.fragments{
                if f.triangles.is_empty() || f.skin.len()!=f.positions.len(){continue}
                let points:Vec<_>=f.positions.iter().copied().map(Vec3::from_array).collect();
                let weights:Vec<_>=f.skin.iter().map(|v|crate::scene::influences(v,inv.len())).collect();
                for (p,(ix,w)) in points.iter().zip(&weights) {
                    for (&j,&weight) in ix.iter().zip(w).filter(|(_,w)|**w>0.) {
                        let j=usize::from(j);let p=inv[j].transform_point3(*p);
                        let b=joint_bounds[j].get_or_insert((p,p));b.0=b.0.min(p);b.1=b.1.max(p);
                        let _=weight;
                    }
                }
                fragments.push(Fragment{points,weights,triangles:f.triangles.clone()});
            }
        }
        Self{fragments,joint_bounds}
    }
    pub(crate) fn new_target(self:&Arc<Self>)->Target{
        Target{surface:self.clone(), flags:vec![0x100;self.fragments.len()], palette:vec![],bounds:None}
    }
}
pub(crate) struct Target {surface:Arc<Surface>,flags:Vec<u16>,palette:Vec<Mat4>,bounds:Option<(Vec3,Vec3)>}
impl Target {
    pub fn allow(&mut self,on:bool){
        for f in &mut self.flags{*f=if on{(*f & !0x100)|0x4000}else{*f|0x100};}
        if !on {self.bounds=None;}
    }
    pub fn clear_frame(&mut self){self.bounds=None;}
    pub fn enabled(&self)->bool{self.flags.iter().any(|f|f&0x4100==0x4000)}
    pub fn pose(&mut self,world:Mat4,joints:&[Mat4],inv:&[Mat4]){
        self.bounds=None;if !self.enabled(){return}
        self.palette.clear();
        for ((g,i),b) in joints.iter().zip(inv).zip(&self.surface.joint_bounds) {
            let m=world * *g;self.palette.push(m * *i);
            if let Some((lo,hi))=b{
                let center=m.transform_point3((*lo+*hi)*0.5);let e=(*hi-*lo)*0.5;
                let ext=m.x_axis.truncate().abs()*e.x+m.y_axis.truncate().abs()*e.y+m.z_axis.truncate().abs()*e.z;
                let b=self.bounds.get_or_insert((center-ext,center+ext));
                b.0=b.0.min(center-ext);b.1=b.1.max(center+ext);
            }
        }
    }
    pub fn cast(&self,o:Vec3,end:Vec3)->Option<(f32,Vec3)>{
        let (lo,hi)=self.bounds?;
        if end.max(o).cmplt(lo).any() || end.min(o).cmpgt(hi).any(){return None}
        let d=end-o;let mut closest=None;
        for (f,flags) in self.surface.fragments.iter().zip(&self.flags){
            if flags&0x4100!=0x4000{continue}
            let points:Vec<_>=f.points.iter().zip(&f.weights).map(|(p,(ix,w))|{
                let mut v=Vec3::ZERO;for k in 0..4{if w[k]>0.{v+=self.palette[usize::from(ix[k])].transform_point3(*p)*w[k];}}v
            }).collect();
            for tr in &f.triangles {
                let [a,b,c]=tr.map(|i|points[usize::from(i)]);
                if let Some(t)=crate::ground::ray_triangle(o.to_array(),d.to_array(),[a,b,c].map(|p|p.to_array()))
                    && t<=1. && closest.is_none_or(|(old,_)|t<old){
                    let mut n=(b-a).cross(c-a).normalize_or_zero();if n.dot(d)>0.{n=-n;}
                    closest=Some((t,n));
                }
            }
        }
        closest
    }
}

pub(crate) struct Leg {pub names:[String;3], pub global:[Mat4;3],pub parents:[Mat4;3],pub rest_sole:f32}
impl Leg {
    /// Rotate about the live hip/knee and preserve both segment lengths
    /// and the animated bend plane. Rotate the foot about the ankle.
    pub fn solve(&self,target:Vec3,normal:Vec3)->Option<[(String,Quat);3]>{
        let [a,b,c]=self.global.map(|m|m.w_axis.truncate());
        let (l1,l2)=(a.distance(b),b.distance(c));let dir=(target-a).try_normalize()?;
        if l1<1e-5||l2<1e-5{return None}
        let reach=a.distance(target).clamp((l1-l2).abs()+1e-5,l1+l2-1e-5);
        let along=(l1*l1-l2*l2+reach*reach)/(2.*reach);
        let bend=(b-a-dir*(b-a).dot(dir)).try_normalize()?;
        let knee=a+dir*along+bend*(l1*l1-along*along).max(0.).sqrt();
        let end=a+dir*reach;
        let rot=|m:Mat4|m.to_scale_rotation_translation().1.normalize();
        let hip=Quat::from_rotation_arc((b-a).normalize(),(knee-a).normalize());
        let shin=Quat::from_rotation_arc((c-b).normalize(),(end-knee).normalize());
        let contact=Quat::from_rotation_arc(Vec3::Y,normal.try_normalize()?);
        let p=self.parents.map(rot);let g=self.global.map(rot);
        let r=[p[0].inverse()*hip*g[0],(hip*p[1]).inverse()*shin*g[1],(shin*p[2]).inverse()*contact*g[2]];
        Some(std::array::from_fn(|j|(self.names[j].clone(),r[j].normalize())))
    }
}
const NAMES:[[&str;3];2]=[["l_upper_leg","l_knee","l_ankle"],["r_upper_leg","r_knee","r_ankle"]];
pub fn tracked(s:&crate::skeleton::Skeleton)->Option<Vec<bool>>{
    let mut keep=vec![false;s.names.len()];
    for n in NAMES.into_iter().flatten(){let mut i=Some(s.names.iter().position(|k|k==n)?);
        while let Some(j)=i{if keep[j]{break} keep[j]=true;i=s.parents[j];}}
    Some(keep)
}
pub fn legs(model:&crysirror_asset::pbr::PbrModel,pose:&[Mat4],world:Mat4)->[Option<Leg>;2]{
    let lookup=|n:&str|model.nodes.iter().position(|k|k.name==n);
    let parent=|n:usize|model.nodes.iter().position(|k|k.children.contains(&n));
    NAMES.map(|names|{
        let [Some(a),Some(b),Some(c)]=names.map(lookup) else{return None};
        let rest= model.skins.iter().find_map(|s|s.joints.iter().position(|n|*n==c).map(|j|s.inverse_bind[j].inverse().w_axis.y))?;
        Some(Leg{names:names.map(str::to_owned),global:[a,b,c].map(|i|world*pose[i]),
            parents:[a,b,c].map(|i|world*parent(i).map_or(Mat4::IDENTITY,|p|pose[p])),rest_sole:rest.max(0.)})
    })
}
