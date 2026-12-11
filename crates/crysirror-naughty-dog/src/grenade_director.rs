// SPDX-License-Identifier: MPL-2.0
//! Single-player AI director. Profiles are resident DC data, not timings
//! derived from which encounter happens to install them.
use crate::dc::{sid, Dc};
use anyhow::Result;
use glam::Vec3;
pub(crate) const SINGLE_PLAYER: u32 = 0xc1b03e95;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Profile {
    pub(crate) interval: [f32; 2],
    anchor_period: f32,
    anchor_distance: f32,
    cooldown_scale: f32,
    two_chance: f32,
}
impl Profile {
    pub(crate) fn read(dc: &Dc, name: u32, dda: f32) -> Result<Option<Self>> {
        let Some(p) = dc.module(sid("grenade-magnet")).and_then(|m| m.entries.iter().find(|e| e.0 == name).map(|e| e.1)) else { return Ok(None) };
        let Some(&d) = dc.symbols.get(&0x0d211e1f) else { return Ok(None) };
        let (lo, mid, hi) = (dc.mem.f32(d+28)?, dc.mem.f32(d+24)?, dc.mem.f32(d+20)?);
        let xs=[lo,0.5*(lo+mid),mid,0.5*(mid+hi),hi];
        let curve = |offset: u32| -> Result<f32> {
            let data = dc.mem.u32(p+offset)?;
            let k = xs.partition_point(|v| *v < dda);
            if k==0 {return dc.mem.f32(data);}
            if k>=5 {return dc.mem.f32(data+16);}
            let a=dc.mem.f32(data+4*(k-1) as u32)?;
            let b=dc.mem.f32(data+4*k as u32)?;
            Ok(a+(b-a)*(dda-xs[k-1])/(xs[k]-xs[k-1]))
        };
        Ok(Some(Self { interval:[dc.mem.f32(p+8)?,dc.mem.f32(p+12)?],anchor_period:curve(0)?,anchor_distance:curve(4)?,cooldown_scale:curve(16)?,two_chance:curve(32)? }))
    }
    fn cooldown(&self, roll:f32)->i64 {
        ((self.interval[0]+(self.interval[1]-self.interval[0])*roll)*300.*self.cooldown_scale) as i64
    }
}

#[derive(Clone,Debug,PartialEq)]
pub(crate) struct Director {
    pub enabled:bool,
    pub name:u32,
    pub profile:Option<Profile>,
    anchor:Vec3,
    anchored:i64,
    last:i64,
    cooldown:i64,
}
impl Default for Director {
    fn default()->Self { Self {enabled:false,name:SINGLE_PLAYER,profile:None,anchor:Vec3::ZERO,anchored:0,last:0,cooldown:0} }
}
impl Director {
    /// 0x510670: does not restart a running countdown.
    pub(crate) fn select(&mut self, name:u32, profile:Option<Profile>) {self.name=name;self.profile=profile;}
    pub(crate) fn enable(&mut self,roll:f32) {
        if self.enabled {return;}
        self.enabled=true; self.anchor=Vec3::ZERO; self.anchored=0;self.last=0;
        self.cooldown=self.profile.as_ref().map_or(0,|p|p.cooldown(roll));
    }
    /// 0x510198/0x5103a0: test an opportunity, never consume a throw
    /// if no NPC skill accepted the request.
    pub(crate) fn opportunity(&mut self, tick:i64, player:Vec3, targeted:bool, riding:bool)->bool {
        let Some(p)=self.profile.as_ref().filter(|_|self.enabled) else {return false};
        if !targeted {self.anchored=tick;self.last=tick;return false}
        let d=player.distance(self.anchor);
        if riding {self.anchor=player;}
        else if tick-self.anchored >= (300.*p.anchor_period) as i64 && d>=p.anchor_distance {
            self.anchor=player;self.anchored=tick;self.last=tick;
        }
        player.distance(self.anchor)<p.anchor_distance && tick-self.last>=self.cooldown
    }
    pub(crate) fn requests(&self,roll:f32)->usize {1+usize::from(self.profile.as_ref().is_some_and(|p|roll<p.two_chance))}
    pub(crate) fn accepted(&mut self,tick:i64,roll:f32) {if let Some(p)=&self.profile { self.last=tick;self.cooldown=p.cooldown(roll); }}
    /// 0x2a13f0: of the 38 populated retail skill slots, only perch (9),
    /// cover (16) and open combat (18) override *both* director callbacks
    /// (+0x3c/+0x40). All four Sla slots inherit the explicit false callbacks
    /// (0x25d04c/54). A specialised scripted attack is not a director request.
    /// This is a necessary capability gate, not a full native skill scheduler.
    pub(crate) fn has_throw_capability(skills: u64) -> bool {
        skills & ((1 << 9) | (1 << 16) | (1 << 18)) != 0
    }
    pub(crate) fn in_range(squared:f32)->bool {(81.0..=625.0).contains(&squared)}
}
