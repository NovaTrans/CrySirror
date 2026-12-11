// SPDX-License-Identifier: MPL-2.0
//! Secondary jointed actor accessory. Main character locomotion or weapon
//! state is never toggled here. BCAS20097 0x1441f8/0x14b2c0 skip slot zero.
use std::sync::Arc;
use anyhow::{Context,Result};
use glam::{Mat4,Quat,Vec3};
use crysirror_physics::{BodyDesc,BodyHandle,BodyKey,BodyKind,ColliderDesc,PhysicsWorld,Pose,Shape};
#[derive(Clone,Debug)]
pub(crate) struct Body {pub joint:usize,pub bind:Mat4,pub mass:Option<f32>,pub radius:f32,pub ends:[Vec3;2]}
#[derive(Clone,Debug)]
pub(crate) struct Cone {pub ab:[usize;2],pub frames:[Mat4;2],pub twist:[f32;2],pub swing:f32}
#[derive(Clone,Debug)]
pub(crate) struct Definition {pub bodies:Vec<Body>,pub cones:Vec<Cone>,pub names:Vec<String>,pub parents:Vec<Option<usize>>,pub bind:Vec<Mat4>}
fn pose(m:Mat4)->Pose {let (_,r,t)=m.to_scale_rotation_translation();Pose{translation:t,rotation:r.normalize()}}
fn matrix(p:Pose)->Mat4{Mat4::from_rotation_translation(p.rotation,p.translation)}
struct Running {world:PhysicsWorld,handles:Vec<BodyHandle>}
pub(crate) struct Instance {
    pub def:Arc<Definition>,pub enabled:bool,sim:Option<Running>, applied:bool,
    pub steps:u64,pub updates:u64,pub tracks:Vec<Track>,
}
impl Instance {
    pub(crate) fn new(def:Arc<Definition>)->Self {Self{def,enabled:true,sim:None,applied:false,steps:0,updates:0,tracks:vec![]}}
    pub(crate) fn set_enabled(&mut self,on:bool){if self.enabled!=on { self.sim=None;self.enabled=on; }}
    fn start(&self,actor:Mat4,joints:&[Mat4])->Result<Running>{
        let mut world=PhysicsWorld::new(1,Default::default())?;let mut handles=vec![];
        for (i,b) in self.def.bodies.iter().enumerate() {
            let [a,z]=b.ends; let delta=z-a;let length=delta.length();
            let rotation=if length>1e-6{Quat::from_rotation_arc(Vec3::Y,delta/length)}else{Quat::IDENTITY};
            let collider=ColliderDesc{shape:Shape::Capsule{radius:b.radius,half_height:length/2.},local_pose:Pose{translation:(a+z)*0.5,rotation},..Default::default()};
            let at=actor*joints[b.joint]*self.def.bind[b.joint].inverse()*b.bind;
            let desc=BodyDesc{pose:pose(at),mass:b.mass,kind:if b.mass.is_some(){BodyKind::Dynamic}else{BodyKind::KinematicPosition},..Default::default()};
            handles.push(world.upsert(BodyKey{id:i as u32+1,generation:1},&desc,&[collider])?);
        }
        for c in &self.def.cones {
            let [a,b]=c.ab.map(|i|handles[i]);
            world.create_swing_twist_joint(a,b,c.frames.map(pose),c.twist,c.swing)?;
        }
        Ok(Running{world,handles})
    }
    /// Full unmodified, animated globals in actor space go in. Only local
    /// transforms of the secondary *dynamic* hair bones come back. A
    /// disabled body immediately relinquishes authored animation overrides.
    pub(crate) fn step(&mut self,seconds:f32,actor:Mat4,joints:&[Mat4])->Result<Vec<(String,Option<Mat4>)>>{
        anyhow::ensure!(joints.len()==self.def.bind.len(),"accessory pose size");
        if !self.enabled{
            if !std::mem::take(&mut self.applied){return Ok(vec![])}
            return Ok(self.def.bodies.iter().filter(|b|b.mass.is_some()).map(|b|(self.def.names[b.joint].clone(),None)).collect())
        }
        if self.sim.is_none(){self.sim=Some(self.start(actor,joints)?);}
        let sim=self.sim.as_mut().context("accessory solver")?;
        for (b,&h) in self.def.bodies.iter().zip(&sim.handles){
            if b.mass.is_none(){sim.world.set_kinematic_target(h,pose(actor*joints[b.joint]*self.def.bind[b.joint].inverse()*b.bind))?;}
        }
        let report=sim.world.advance(f64::from(seconds))?;
        self.steps+=u64::from(report.steps);
        if report.steps==0{return Ok(vec![])}
        let mut dynamic=std::collections::HashMap::new();
        for (b,&h) in self.def.bodies.iter().zip(&sim.handles){
            if b.mass.is_some(){
                let m=actor.inverse()*matrix(sim.world.state(h)?.pose)*b.bind.inverse()*self.def.bind[b.joint];
                dynamic.insert(b.joint,m);
            }
        }
        let mut edits=Vec::with_capacity(dynamic.len());
        for b in self.def.bodies.iter().filter(|b|b.mass.is_some()){
            let p=self.def.parents[b.joint];
            let mut parent=p.map_or(Mat4::IDENTITY,|i|joints[i]);
            let mut anc=p;
            while let Some(j)=anc{
                if let Some(m)=dynamic.get(&j){parent=*m*joints[j].inverse()*parent;break;}
                anc=self.def.parents[j];
            }
            edits.push((self.def.names[b.joint].clone(),Some(parent.inverse()*dynamic[&b.joint])));
        }
        self.applied=true; self.updates+=edits.len() as u64;
        Ok(edits)
    }
}

#[derive(Clone)]
pub(crate) struct Track {name:String,source:String,time:f32,speed:f32,weight:f32,looping:bool,additive:bool,layer:u32}
pub(crate) struct Library {pub def:Arc<Definition>,pub pose:PoseLibrary}
impl std::ops::Deref for Library {type Target=PoseLibrary;fn deref(&self)->&PoseLibrary{&self.pose}}
impl std::ops::DerefMut for Library {fn deref_mut(&mut self)->&mut PoseLibrary{&mut self.pose}}
pub(crate) struct PoseLibrary {pub base:crysirror_asset::pbr::PbrModel,external:std::collections::HashMap<(String,String),crysirror_asset::pbr::Clip>}
impl Library {
    pub(crate) fn new(rig:&crate::scene::Rig,d:Definition)->Result<Self>{
        Ok(Self{def:Arc::new(d),pose:PoseLibrary::new(rig,None)?})
    }
}
impl PoseLibrary {
    pub(crate) fn new(rig:&crate::scene::Rig,keep:Option<&[bool]>)->Result<Self>{
        let doc=crate::scene::tracked_animation_library(rig,keep);
        let base=crysirror_asset::pbr::load_geometry(&doc.to_glb()?,|_| anyhow::bail!("external accessory rig resource"))?;
        Ok(Self{base,external:Default::default()})
    }
    pub(crate) fn add_external(&mut self,name:&str,src:&crysirror_asset::pbr::PbrModel){
        for clip in &src.animations {self.external.insert((name.into(),clip.name.clone()),crysirror_asset::anim::retarget(src,clip,&self.base));}
    }
    pub(crate) fn evaluate(&self,tracks:&mut Vec<Track>,command:Option<&serde_json::Value>,dt:f32)->Result<Vec<Mat4>>{
        if let Some(c)=command {
            tracks.clear();
            if let Some(ls)=c["animation"]["layers"].as_array() {for l in ls{
                let Some(name)=l["clip"].as_str()else{continue};
                tracks.push(Track{name:name.into(),source:l["source"].as_str().unwrap_or("").into(),
                    time:l["time"].as_f64().unwrap_or(0.) as f32,speed:l["speed"].as_f64().unwrap_or(1.) as f32,
                    weight:l["weight"].as_f64().unwrap_or(1.) as f32,looping:l["looping"].as_bool().unwrap_or(true),
                    additive:l["additive"].as_bool().unwrap_or(false),layer:l["layer"].as_u64().unwrap_or(0) as u32});
            }}
        }else{for t in tracks.iter_mut(){t.time+=dt*t.speed;}}
        let mut layers=vec![];
        for t in tracks.iter() {
            let c=self.external.get(&(t.source.clone(),t.name.clone())).or_else(||self.base.animations.iter().find(|c|c.name==t.name))
                .with_context(||format!("unknown live rig clip {}",t.name))?;
            layers.push(crysirror_asset::anim::PoseLayer{clip:c,time:t.time,weight:t.weight,looping:t.looping,layer:t.layer,additive:t.additive});
        }
        Ok(crysirror_asset::anim::global_pose(&self.base,&crysirror_asset::anim::local_pose_layered(&self.base,&layers)))
    }
}
