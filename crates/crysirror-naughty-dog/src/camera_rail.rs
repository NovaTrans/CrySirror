// SPDX-License-Identifier: MPL-2.0
//! The three camera rail controllers chosen by native 0x352e28. The spline
//! describes the *player path*. Camera eyes and rotations come from separately
//! placed spawners carrying a path ID, knot ordinal, and horizontal FOV.
use crate::{nav::Spline, scene::SpawnerRecord, ss::Property};
use glam::{Quat, Vec3};

pub(crate) const FOLLOW: u32 = 0xab040cdb;
pub(crate) const DAMPED: u32 = 0xec5e3b7f;
pub(crate) const TIMED: u32 = 0x9b26584e;
pub(crate) const SEMI_FIXED: u32 = 0x3224c57a;

/// Native CameraControlSemiFixed (factory 0x352e28, init 0x363b84,
/// update 0x364030), NOT a fixed spawner lens. The camera translates along
/// the named local line / plane. Offsets and FOV are spawner parameters
/// loaded by 0x33e164. The final orientation is a world-up look-at.
#[derive(Clone,Copy,Debug)]
pub(crate) struct SemiFixed {
    origin:Vec3, basis:Quat, axes:[bool;3],
    eye_offset:Option<Vec3>, target_offset:Option<Vec3>, fov:Option<f32>,
}
impl SemiFixed {
    pub fn new(cam:&SpawnerRecord, origin:[f32;3], rotation:[f32;4])->Self{
        let prop=|id|cam.properties.iter().find(|(k,_)|*k==id).map(|(_,v)|v);
        let vector=|id|match prop(id){Some(Property::Vec4(v))=>Some(Vec3::new(v[0],v[1],v[2])),_=>None};
        let axes=match prop(0xc912c842){Some(Property::Str(v))=>v.as_bytes(),_=>&[]};
        let fov=match prop(0x6fbd6d25){Some(Property::Float(f))=>Some(*f),Some(Property::Int(f))=>Some(*f as f32),_=>None};
        Self{origin:origin.into(),basis:Quat::from_array(rotation).normalize(),axes:[b'x',b'y',b'z'].map(|c|axes.iter().any(|v|v.eq_ignore_ascii_case(&c))),
            eye_offset:vector(0xc0eb4216),target_offset:vector(0xeffa69c5),fov}
    }
    pub fn sample(&self,actor:Vec3,settings:&crate::camera_settings::CameraSettings)->Option<Lens>{
        let target=actor+self.basis*self.target_offset.unwrap_or(settings.semi_target_offset);
        let delta=self.basis.conjugate()*(target-self.origin);
        // One selected axis: project onto its line (0x363dac).
        // Two: remove the unused axis along the plane normal (0x363b04).
        // Both zero and three take the original fixed-anchor branch.
        let local=if (1..=2).contains(&self.axes.iter().filter(|x|**x).count()) {
            Vec3::from_array(std::array::from_fn(|k|if self.axes[k]{delta[k]}else{0.}))
        }else{Vec3::ZERO};
        let pos=self.origin+self.basis*(local+self.eye_offset.unwrap_or(settings.semi_eye_offset));
        let z=(target-pos).try_normalize()?;
        let x=Vec3::Y.cross(z).try_normalize()?; let y=z.cross(x);
        Some(Lens{pos,rot:Quat::from_mat3(&glam::Mat3::from_cols(x,y,z)).normalize(),
            hfov:self.fov.unwrap_or(settings.semi_fov)})
    }
}
const ASSOCIATION: u32 = 0x4ac9e1ee;
const ORDINAL: u32 = 0x05c73d34;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Lens {
    pub pos: Vec3,
    pub rot: Quat,
    pub hfov: f32,
}
impl Lens {
    pub fn between(self, other: Self, t: f32) -> Self {
        Self { pos:self.pos.lerp(other.pos,t), rot:self.rot.slerp(other.rot,t).normalize(), hfov:self.hfov+(other.hfov-self.hfov)*t }
    }
}
/// Native camera transition (0x354f40/0x362d10). Time is an integer 300Hz
/// quantity. The nonlinear angle is remapped through sin then through the
/// cubic at 0x109a390, initialized at 0x922374 to [-2,3,0,0].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Transition { pub from: Lens, pub source: Option<u32>, start: i64, ticks: i64 }
impl Transition {
    pub fn new(from:Lens,source:Option<u32>,now:f64,seconds:f32)->Option<Self>{
        if !seconds.is_finite() || seconds<=0.{return None}
        let ticks=(300.*seconds) as i64;
        (ticks>0).then_some(Self{from,source,start:(now*300.).round() as i64,ticks})
    }
    pub fn weight(&self,now:f64)->f32 {
        let t=(((now*300.).round() as i64-self.start) as f32/self.ticks as f32).clamp(0.,1.);
        let a=std::f32::consts::PI/16.; let b=7.*a;
        let s=(((a+(b-a)*t).sin()-a.sin())/(b.sin()-a.sin())).clamp(0.,1.);
        s*s*(3.-2.*s)
    }
}
impl Lens {
    pub fn from_axes(pos:[f32;3],forward:[f32;3],up:[f32;3],vfov:f32,aspect:f32)->Option<Self>{
        let z=Vec3::from_array(forward).try_normalize()?;
        let x=Vec3::from_array(up).cross(z).try_normalize()?;
        let y=z.cross(x);
        Some(Self{pos:pos.into(),rot:Quat::from_mat3(&glam::Mat3::from_cols(x,y,z)).normalize(),
            hfov:2.*((vfov.to_radians()*0.5).tan()*aspect).atan().to_degrees()})
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Key { pub ordinal: usize, pub id:u32, pub hfov:f32 }
pub(crate) fn key(cam:&SpawnerRecord,path:u32)->Option<Key> {
    use crate::dc::sid;
    if !cam.properties.iter().any(|(k,v)| *k==ASSOCIATION && match v{Property::Sid(x)=>*x==path,Property::Str(s)=>sid(s)==path,_=>false}) {return None;}
    let ordinal=cam.properties.iter().find_map(|(k,v)|if let (ORDINAL,Property::Int(i))=(*k,v){usize::try_from(*i).ok()}else{None})?;
    let hfov=cam.properties.iter().find_map(|(k,v)|if *k==sid("fov"){match v{Property::Float(f)=>Some(*f),Property::Int(i)=>Some(*i as f32),_=>None}}else{None}).unwrap_or(75.);
    Some(Key {ordinal,id:sid(&cam.name),hfov})
}
// sub_3ffec: retail damped scalar integrator, also used to filter the
// remaining positional distance of the composed camera in 0x3688a8.
fn damp(v:&mut f32,current:f32,target:f32,dt:f32,rate:f32)->f32{
    let x=rate*dt; let decay=(1.+x+0.48*x*x+0.235*x*x*x).recip();
    let displacement=current-target;
    let a=dt*(rate*displacement+*v);
    *v=(*v-rate*a)*decay;
    target+(displacement+a)*decay
}
#[derive(Clone, Debug)]
pub(crate) struct Rail {
    pub path:u32, pub keys:Vec<Key>, pub mode:u32, pub rate:f32, pub duration:f32,
    param:Option<f32>, pv:f32, dv:f32, last:Option<Lens>,
    frame_angles:[f32;2], frame_velocity:[f32;2],
}
impl Rail {
    pub fn new(path:u32,keys:Vec<Key>,mode:u32,rate:f32,duration:f32)->Self{
        Self{path,keys,mode,rate,duration,param:None,pv:0.,dv:0.,last:None,frame_angles:[0.;2],frame_velocity:[0.;2]}
    }
    /// After sampling/damping the authored lens, 0x3688a8 calls 0x344c80
    /// unless setup byte +308 is set. Its neutral-right-stick angle limiter
    /// (0x344248) allows the player to roam inside the original composition;
    /// only pan/tilt beyond ±0.4/±0.2 of horizontal FOV is taken up, with
    /// the native rate 15. Do not force look-at or move the rail's eye.
    pub fn framed(&mut self, lens:Lens, player:Vec3, dt:f32, locked:bool)->Lens {
        if locked || self.mode==TIMED {return lens;}
        let d=lens.rot.conjugate()*(player-lens.pos);
        if !d.is_finite() || d.length_squared()<1e-8 {return lens;}
        let yaw=d.x.atan2(d.z).to_degrees();
        let pitch=d.y.atan2(d.x.hypot(d.z)).to_degrees();
        // Clamp last correction, not a fixed centre: native retains its
        // current angle while the player stays within the authored bounds.
        for (i,(angle,fraction)) in [(yaw,0.4),(pitch,0.2)].into_iter().enumerate(){
            let fov=lens.hfov*fraction;
            let target=self.frame_angles[i].clamp(angle-fov,angle+fov);
            self.frame_angles[i]=damp(&mut self.frame_velocity[i],self.frame_angles[i],target,dt,15.);
        }
        let rot=(lens.rot*Quat::from_rotation_y(self.frame_angles[0].to_radians())
            *Quat::from_rotation_x(-self.frame_angles[1].to_radians())).normalize();
        Lens{rot,..lens}
    }
    pub fn sample(&mut self,spline:&Spline,player:Vec3,dt:f32,mut pose:impl FnMut(&Key)->Option<Lens>)->Option<Lens>{
        let segments=spline.points.len().checked_sub(usize::from(!spline.closed()))?;
        if segments==0 || self.keys.is_empty(){return None;}
        // sub_35ae0 stores normalized segment index, NOT normalized arc distance.
        let (i,u)=spline.locate(spline.closest_distance(player));
        let nearest=(i as f32+u)/segments as f32;
        let t=match (self.mode,self.param) {
            (TIMED,_) if self.duration<0.01=>1.,
            (TIMED,Some(last))=>(last+dt/self.duration).min(1.),
            (TIMED,None)=>0.,
            (DAMPED,Some(last))=>damp(&mut self.pv,last,nearest,dt,self.rate*10.),
            _=>nearest,
        };
        self.param=Some(t);
        // 0x367720 sorts camera keys by their declared control point, then
        // blends adjacent camera LOCATORS, not tangents or positions on the
        // character's rail. Interpolation also covers the final closed span.
        let knot=t*segments as f32;
        let j=self.keys.partition_point(|k| k.ordinal as f32<=knot);
        let (a,b,w)=match (j,self.keys.len(),spline.closed()){
            (_,_,true) if j==0||j==self.keys.len()=>{
                let a=self.keys.last()?;let b=&self.keys[0];
                let end=b.ordinal+segments;let x=if j==0{knot+segments as f32}else{knot};
                (a,b,((x-a.ordinal as f32)/(end-a.ordinal).max(1) as f32).clamp(0.,1.))
            }
            (0,_,_)=>(self.keys.first()?,self.keys.first()?,0.),
            (j,n,_) if j==n=>(self.keys.last()?,self.keys.last()?,0.),
            (j,_,_)=>{let a=&self.keys[j-1];let b=&self.keys[j];(a,b,((knot-a.ordinal as f32)/(b.ordinal-a.ordinal).max(1) as f32).clamp(0.,1.))}
        };
        let target=pose(a)?.between(pose(b)?,w);
        let out=if let Some(last)=self.last {
            let gap=last.pos.distance(target.pos);
            let remaining=damp(&mut self.dv,gap,0.,dt,self.rate*8.);
            let f=if gap>0.01{(1.-remaining/gap).clamp(0.,1.)}else{1.};
            last.between(target,f)
        }else{target};
        self.last=Some(out); Some(out)
    }
}

#[cfg(test)]
mod transition_tests {
    use super::*;
    fn lens()->Lens{Lens{pos:Vec3::ZERO,rot:Quat::IDENTITY,hfov:75.}}
    #[test]
    fn rail_framing_keeps_authored_eye_and_composition_and_excludes_timed_and_locked_cameras(){
        let base=lens();
        let mut r=Rail::new(7,vec![],DAMPED,0.25,10.);
        let at=Vec3::new(0.,-6.,6.);
        let mut visible=base;
        for _ in 0..200{visible=r.framed(base,at,1./60.,false);}
        assert_eq!(visible.pos,base.pos); assert_eq!(visible.hfov,75.);
        let local=visible.rot.conjugate()*at;
        assert!((local.y.atan2(local.z).to_degrees()+15.).abs()<0.05);
        assert!(r.framed(base,at,1./60.,true).rot.abs_diff_eq(base.rot,1e-5));
        let mut t=Rail::new(7,vec![],TIMED,1.,2.);
        assert!(t.framed(base,at,1./60.,false).rot.abs_diff_eq(base.rot,1e-5));
        let mut f=Rail::new(7,vec![],FOLLOW,1.,2.);
        assert!(f.framed(base,Vec3::new(0.,0.5,4.),1./60.,false).rot.abs_diff_eq(base.rot,1e-5));
    }
    #[test]
    fn fixed_transition_matches_the_authored_unidirectional_weight_and_native_tick_clock(){
        let t=Transition::new(lens(),Some(17),4.,4.).unwrap();
        for (sec,w) in [(3.,0.),(4.,0.),(5.,0.28403392),(6.,0.7205316),(7.,0.956485),(8.,1.),(12.,1.)] {
            assert!((t.weight(sec)-w).abs()<2e-6,"{sec}: {}",t.weight(sec));
        }
        assert!(Transition::new(lens(),None,0.,0.).is_none());
        assert!(Transition::new(lens(),None,0.,0.001).is_none());
    }
}
