// SPDX-License-Identifier: MPL-2.0
//! Opt-in provenance checks for the original disc replay. Both visits have
//! train-wreck-climb in train-wreck-climb-fg. Neither name identifies a visit.
use crate::dc::sid;
use anyhow::{Result, bail, ensure};

#[derive(Debug)]
pub(crate) struct Guard {
    opening: bool,
    pub(crate) new_game: bool,
    pub(crate) intro_played: bool,
    observing: bool,
    ticks: u16,
    pub(crate) verified: bool,
    bench: bool,
    pub(crate) interior_views: u8,
    pub(crate) window_playable: bool,
    pub(crate) shutter_beats: u8,
    pub(crate) exterior_playable: bool,
    pub(crate) summit_beats: u8,
    pub(crate) roof_playable: bool,
    pub(crate) treadmill_beats: u8,
    pub(crate) treadmill_playable: bool,
    pub(crate) treadmill_reloads: u16,
    pub(crate) snow: SnowProof,
    on_treadmill: bool,
    jumped_from_seat: bool,
    last_seat_d_tick: Option<u16>,
    window_ticks: u16,
}

/// Require a single ordered chain of observable events after Flynn's feature.
#[derive(Debug,Default)]
pub(crate) struct SnowProof {
    pub(crate) beat:u8,
    wake:Option<[f32;3]>,
}
impl SnowProof {
    fn load(&mut self, sub:&str, crossed_cliff:bool) {
        match sub {
            "train-wreck-burning-tree" if crossed_cliff => { self.beat=1; self.wake=None; }
            "train-wreck-cattle-car" if self.beat==4 => self.beat=5,
            "train-wreck-cattle-car" if self.beat>=5 => self.beat=0, // reset, not continuation
            "train-wreck-flaming-boxcar" if self.beat==14=>self.beat=15,
            "train-wreck-flaming-boxcar" if self.beat>=15=>self.beat=0,
            _=>{}
        }
    }
    pub(crate) fn active(&self)->bool {(1..=13).contains(&self.beat)}
    pub(crate) fn observe(&mut self, at:[f32;3], lay:bool, getting_up:bool, moving:bool, quartet:bool, end:bool, door_duet:bool, inside:bool) {
        match self.beat {
            1 if lay=> {self.wake=Some(at);self.beat=2;}
            2 if getting_up=>self.beat=3,
            3 if moving && self.wake.is_some_and(|p| (at[0]-p[0]).hypot(at[2]-p[2])>2.)=>self.beat=4,
            5 if quartet=>self.beat=6,
            6 if end=>self.beat=7,
            8 if door_duet=>self.beat=9,
            9 if moving && inside=>self.beat=10,
            _=>{}
        }
    }
    pub(crate) fn gate_contact(&mut self, owner:u32) {
        if self.beat==11 && owner==sid("cattle-car-exit-lock-1") { self.beat=12; }
    }
    pub(crate) fn gate(&mut self, failed:bool, chain:bool, opened:bool) {
        match self.beat {10 if failed=>self.beat=11,12 if chain=>self.beat=13,13 if opened=>self.beat=14,_=>{}}
    }
    pub(crate) fn pickup(&mut self,who:u32,weapon:u32,qty:i32) {
        if self.beat==7 && who==sid("pickup-pistol-semi-b-1") && weapon==0xf7dbf4c5 && qty>0 {self.beat=8;}
    }
}

impl Guard {
    pub(crate) fn new(value: &str) -> Result<Self> {
        let opening = match value { "first" => true, "revisit" => false, _ => bail!("ND_VERIFY_TRAIN_ROUTE must be first or revisit") };
        Ok(Self { opening, new_game: false, intro_played: false, observing: false, ticks: 0, verified: false, bench: false, interior_views: 0, window_playable: false, shutter_beats: 0, exterior_playable: false, summit_beats:0, roof_playable:false, treadmill_beats:0, treadmill_playable:false, treadmill_reloads:0, snow:SnowProof::default(), on_treadmill:false, jumped_from_seat: false, last_seat_d_tick: None, window_ticks: 0 })
    }
    // Observe the actual subnode and world passed to level loading, not the
    // replay filename or chapter passed to a launcher.
    pub(crate) fn plan(&mut self, chapter: &str, sub: &str, level: &str, world: &str) -> Result<()> {
        if !matches!(chapter, "train-wreck-first" | "train-wreck") {
            ensure!(self.verified || matches!(chapter, "pre-game" | "main-menu" | "online"), "unexpected story chapter {chapter} before train proof");
            return Ok(());
        }
        let (wanted, wanted_world) = if self.opening { ("train-wreck-first", "world-train-wreck-first") } else { ("train-wreck", "world-train-wreck") };
        ensure!((chapter, world) == (wanted, wanted_world), "wrong train replay: actual {chapter}/{sub} in {world}, expected {wanted}/{wanted_world}");
        if self.verified {
            if self.summit_pending() && self.summit_beats==3 && sub=="train-wreck-treadmill" {self.roof_playable=true;}
            // A later load of the same checkpoint is a new attempt. Never
            // join part of a failed run to the next life's cliff animation.
            if self.on_treadmill && sub=="train-wreck-treadmill" {
                self.treadmill_beats=0; self.treadmill_reloads=self.treadmill_reloads.saturating_add(1);
            } else if self.on_treadmill && self.treadmill_beats==5 && sub=="movie-intro-flashback-flynn" {
                self.treadmill_playable=true;
            }
            if self.opening { self.snow.load(sub,self.treadmill_playable); }
            self.on_treadmill=self.roof_playable && sub=="train-wreck-treadmill";
            self.bench = self.opening && sub == "train-wreck-bench-climb";
            return Ok(());
        }
        ensure!(level == "train-wreck-climb-fg", "wrong train level {level} at {chapter}/{sub}");
        if sub == "movie-intro-cliffhanger" {
            ensure!(self.opening && self.new_game, "opening movie must be entered by ordinary New Game");
        } else {
            ensure!(sub == "train-wreck-climb", "unexpected first train task {sub}");
            ensure!(!self.opening || (self.new_game && self.intro_played), "opening climb without real New Game and opening film");
            self.observing = true;
        }
        Ok(())
    }
    pub(crate) fn window_pending(&self) -> bool { self.verified && self.bench && !self.window_playable }
    // The physical interior-entry region dispatches a57b4413 only for this
    // task record. Its first visit runs both fixed intro cameras, then the
    // authored three-dimensional follow rail. Do not infer camera delivery
    // from the requested states: record the handlers actually bound.
    pub(crate) fn record_window(&mut self, state: Option<u32>, view: Option<u32>, follow: bool, on_d: bool, jump: bool, reached_c: bool) {
        if !self.window_pending() || state != Some(0xa57b4413) { return; }
        let next = [sid("interior-intro-cam-1"), sid("interior-intro-cam-2"), 0x06bf4f1d];
        let i = usize::from(self.interior_views);
        if i < next.len() && view == Some(next[i]) && (i != 2 || follow) { self.interior_views += 1; }
        if self.interior_views == 3 && follow && view == Some(next[2]) {
            // The gameplay update may detach the source grip in the
            // same tick as the button arrives. Use its *previous tick*.
            self.window_ticks=self.window_ticks.saturating_add(1);
            if on_d { self.last_seat_d_tick=Some(self.window_ticks); }
            self.jumped_from_seat |= jump && self.last_seat_d_tick.is_some_and(|t|self.window_ticks.saturating_sub(t)<=1);
            self.window_playable |= self.jumped_from_seat && reached_c;
        }
    }
    pub(crate) fn exterior_pending(&self)->bool{ self.verified && self.bench && self.window_playable && !self.exterior_playable }
    /// First interior handoff must already have passed. Require the original
    /// shutter process's live state AND three sourced simultaneous actor clips;
    /// the camera cut, subsequent exterior rail, then real controller motion
    /// on the car itself. Merely attaching to another seat never qualifies.
    pub(crate) fn record_exterior(&mut self,state:Option<u32>,three_clips:bool,view:Option<u32>,rail:bool,controlled_shuffle:bool){
        if !self.exterior_pending(){return;}
        match self.shutter_beats{
            0 if state==Some(0x2cd0c6b9) && three_clips=>self.shutter_beats=1,
            1 if view==Some(sid("cam-bench-exit-1"))=>self.shutter_beats=2,
            2 if view==Some(0x183d5aef) && rail=>self.shutter_beats=3,
            3 if controlled_shuffle=>self.exterior_playable=true,
            _=>{}
        }
    }
    pub(crate) fn summit_pending(&self)->bool {self.bench && self.exterior_playable && !self.roof_playable}
    /// Require consecutive physical/script handoffs. A checkpoint into the
    /// later task or a door caught accidentally cannot certify the climb.
    pub(crate) fn record_summit(&mut self,climbed_pipe:bool,playable_jump:bool,on_broken_door:bool){
        if !self.summit_pending(){return;}
        match self.summit_beats {
            0 if climbed_pipe=>self.summit_beats=1,
            1 if playable_jump=>self.summit_beats=2,
            2 if on_broken_door=>self.summit_beats=3,
            _=>{}
        }
    }
    pub(crate) fn treadmill_pending(&self)->bool { self.on_treadmill && !self.treadmill_playable }
    /// Native, sourced actor/performance sequence, not elapsed test frames.
    pub(crate) fn record_treadmill(&mut self,beat:u8){
        if self.treadmill_pending() && (1..=5).contains(&beat) && beat==self.treadmill_beats+1 {self.treadmill_beats=beat;}
    }
    pub(crate) fn observing(&self) -> bool { self.observing && !self.verified }
    // Original ss-train-wreck.bin cliff-camera process (0x5aea301b) selects
    // a different initial story state for each physical task record. The
    // opening posts b2beed83; the return branch animates the hanging door
    // and spawns the bench/barrel. A shared mesh or checkpoint is no proof.
    pub(crate) fn observe(&mut self, state: Option<u32>) -> Result<()> {
        if !self.observing() { return Ok(()); }
        let first = sid("cam-climb-zoom-1"); let revisit = sid("cam-climb-zoom-2");
        if state.is_some_and(|s| s == first || s == revisit) {
            ensure!(state == Some(if self.opening {first} else {revisit}), "wrong original cliff-camera story state {state:x?}");
            self.verified = true;
        } else {
            self.ticks += 1;
            ensure!(self.ticks < 300, "no original cliff-camera entry in first 300 active script ticks");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuses_duplicate_chapter_skipped_film_and_crossed_script() -> Result<()> {
        let mut g = Guard::new("first")?;
        let first = ("train-wreck-first", "train-wreck-climb-fg", "world-train-wreck-first");
        assert!(g.plan("train-wreck", "train-wreck-climb", first.1, "world-train-wreck").is_err());
        assert!(g.plan(first.0, "train-wreck-climb", first.1, first.2).is_err());
        g.new_game = true;
        g.plan(first.0,"movie-intro-cliffhanger",first.1,first.2)?;
        assert!(g.plan(first.0,"train-wreck-climb",first.1,first.2).is_err());
        g.intro_played=true;
        g.plan(first.0,"train-wreck-climb",first.1,first.2)?;
        assert!(g.observe(Some(sid("cam-climb-zoom-2"))).is_err());
        g.observe(Some(sid("cam-climb-zoom-1")))?;
        assert!(g.verified);
        g.plan(first.0, "train-wreck-bench-climb", first.1, first.2)?;
        for name in ["interior-intro-cam-1","interior-intro-cam-2"] { g.record_window(Some(0xa57b4413),Some(sid(name)),false,false,false,false); }
        g.record_window(Some(0xa57b4413),Some(0x06bf4f1d),false,true,true,false);
        assert_eq!(g.interior_views,2);
        g.record_window(Some(0xa57b4413),Some(0x06bf4f1d),true,false,false,true);
        assert!(!g.window_playable);
        g.record_window(Some(0xa57b4413),Some(0x06bf4f1d),true,true,false,false);
        g.record_window(Some(0xa57b4413),Some(0x06bf4f1d),true,false,true,false);
        assert!(!g.window_playable);
        g.record_window(Some(0xa57b4413),Some(0x06bf4f1d),true,false,false,true);
        assert!(g.window_playable);
        g.record_exterior(Some(0x2cd0c6b9),false,Some(0x183d5aef),true,true);
        assert_eq!(g.shutter_beats,0);
        g.record_exterior(Some(0x2cd0c6b9),true,None,false,false);
        g.record_exterior(None,false,Some(sid("cam-bench-exit-1")),false,false);
        g.record_exterior(None,false,Some(0x183d5aef),true,false);
        assert!(!g.exterior_playable);
        g.record_exterior(None,false,Some(0x183d5aef),true,true);
        assert!(g.exterior_playable);
        g.record_summit(false,true,true);
        assert_eq!(g.summit_beats,0);
        g.record_summit(true,false,false);
        g.record_summit(false,true,false);
        g.record_summit(false,false,true);
        assert!(!g.roof_playable);
        g.plan(first.0,"train-wreck-treadmill",first.1,first.2)?;
        assert!(g.roof_playable);
        g.record_treadmill(2);
        assert_eq!(g.treadmill_beats,0);
        for b in 1..=3 { g.record_treadmill(b); }
        g.plan(first.0,"train-wreck-treadmill",first.1,first.2)?;
        assert_eq!((g.treadmill_beats,g.treadmill_reloads),(0,1));
        for b in 1..=5 { g.record_treadmill(b); }
        assert!(!g.treadmill_playable);
        g.plan(first.0,"movie-intro-flashback-flynn",first.1,first.2)?;
        assert!(g.treadmill_playable);
        let w=[0.;3];let far=[4.,0.,0.];
        g.plan(first.0,"train-wreck-burning-tree",first.1,first.2)?;
        g.snow.observe(w,true,false,false,false,false,false,false);
        g.snow.observe(w,false,true,false,false,false,false,false);
        g.snow.observe(far,false,false,true,false,false,false,false);
        g.plan(first.0,"train-wreck-cattle-car",first.1,first.2)?;
        assert_eq!(g.snow.beat,5);
        g.snow.observe(far,false,false,false,true,false,false,false);
        g.snow.pickup(sid("pickup-pistol-semi-b-1"),0xf7dbf4c5,22);
        assert_eq!(g.snow.beat,6); // A canceled squeeze is not a finish.
        g.snow.observe(far,false,false,false,false,true,false,false);
        g.snow.pickup(sid("pickup-pistol-semi-b-1"),0xf7dbf4c5,22);
        g.snow.observe(far,false,false,false,false,false,true,false);
        g.snow.observe(far,false,false,true,false,false,false,true);
        assert_eq!(g.snow.beat,10);
        g.snow.gate_contact(sid("cattle-car-exit-lock-1"));
        g.snow.gate(false,true,true);assert_eq!(g.snow.beat,10);
        g.snow.gate(true,false,false);g.snow.gate_contact(sid("door"));
        assert_eq!(g.snow.beat,11);g.snow.gate_contact(sid("cattle-car-exit-lock-1"));
        g.snow.gate(false,true,false);g.snow.gate(false,false,true);
        g.snow.load("train-wreck-flaming-boxcar",true);assert_eq!(g.snow.beat,15);
        g.plan(first.0,"train-wreck-cattle-car",first.1,first.2)?;
        assert_eq!(g.snow.beat,0);
        let mut r=Guard::new("revisit")?;
        r.plan("train-wreck","train-wreck-climb",first.1,"world-train-wreck")?;
        r.observe(Some(sid("cam-climb-zoom-2")))?;
        assert!(r.verified);
        Ok(())
    }
}
