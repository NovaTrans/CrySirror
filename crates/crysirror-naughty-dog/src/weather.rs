// SPDX-License-Identifier: MPL-2.0
//! BCAS20097's six 64×64 character wet masks (0x384B40).
//! The PPU fills both texture buffers on a script write. Each update
//! either copies the previous buffer or applies the drying table once.
const EDGE: usize = 64;
const TEXELS: usize = EDGE * EDGE;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WetMask {
    buffers: [Vec<u8>; 2],
    enabled: bool,
    last_dry: f32,
    sample: usize,
}

impl Default for WetMask {
    fn default() -> Self {
        Self { buffers: Default::default(), enabled: true, last_dry: 0., sample: 0 }
    }
}

impl WetMask {
    pub(crate) fn enable(&mut self, enabled: bool) { self.enabled = enabled; }

    pub(crate) fn fill(&mut self, value: f32) {
        // fctiwz, then the low byte for memset (0x3841FC).
        let value = ((value * 255.) as i32) as u8;
        for b in &mut self.buffers {
            b.resize(TEXELS, 0);
            b.fill(value);
        }
        self.sample = 0;
    }

    /// 0x37b034 selects positive add (0x383ff8) or absolute-value
    /// subtract (0x384090). Both parity masks are updated in-place and
    /// saturate, including when drying is disabled. No UV selection.
    pub(crate) fn add_uniform(&mut self, change:f32) {
        if !change.is_finite() {return;}
        let magnitude=(change.abs()*255.) as i32;
        // Positive fctiwz -> lbz, not an implicit normalized float clamp.
        let step=if change>0. {magnitude as u8} else {magnitude.min(255) as u8};
        if step==0 {return;}
        for buf in &mut self.buffers {
            if change<=0. && buf.is_empty(){continue;}
            buf.resize(TEXELS,0);
            for v in buf { *v=if change>0. {v.saturating_add(step)} else {v.saturating_sub(step)}; }
        }
    }

    /// The script entry passes zero for both mode bytes (0x13E7A8).
    /// In this mode sub_384748 paints 0xff, inclusive of the last texel.
    pub(crate) fn paint(&mut self, uv: [f32; 4]) -> anyhow::Result<()> {
        if !self.enabled {
            return Ok(());
        }
        anyhow::ensure!(uv.iter().all(|v| (0.0..=1.0).contains(v)), "wet-mask rectangle outside the native texture");
        let [x0, y0, x1, y1] = uv.map(|v| (v * (EDGE - 1) as f32) as usize);
        self.sample = y0 * EDGE + x0;
        if x0 <= x1 && y0 <= y1 {
            for pixels in &mut self.buffers {
                pixels.resize(TEXELS, 0);
                for y in y0..=y1 {
                    pixels[y * EDGE + x0..=y * EDGE + x1].fill(255);
                }
            }
        }
        Ok(())
    }

    /// 0x384748, additive collision mode. Limit the old texel plus the
    /// authored step, then apply the original +1 saturating transfer table.
    fn accumulate(&mut self, uv: [f32; 4], cap: u8) {
        if !self.enabled { return; }
        let [x0, y0, x1, y1] = uv.map(|v| (v * (EDGE - 1) as f32) as usize);
        self.sample = y0 * EDGE + x0;
        for pixels in &mut self.buffers {
            pixels.resize(TEXELS, 0);
            for y in y0..=y1 {
                for v in &mut pixels[y * EDGE + x0..=y * EDGE + x1] {
                    *v = v.saturating_add(25).min(cap).saturating_add(1);
                }
            }
        }
    }

    fn advance(&mut self, now: f32, period: f32, destination: usize) {
        let [a, b] = &mut self.buffers;
        let (src, dst) = if destination == 0 { (b, a) } else { (a, b) };
        if !self.enabled || src.is_empty() || (src[self.sample] == 0 && dst[self.sample] == 0) {
            return;
        }
        if now - self.last_dry >= period {
            self.last_dry = now;
            for (out, value) in dst.iter_mut().zip(src) {
                // Original lookup at 0xB2CB80: 0, 0, 0, 2, 3, ... 254.
                *out = if *value <= 2 { 0 } else { *value - 1 };
            }
        } else {
            dst.copy_from_slice(src);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WetMasks {
    pub(crate) slots: [WetMask; 6],
    pub(crate) period: f32,
    pub(crate) ground_enabled: bool,
    pub(crate) pending_contacts: u32,
    pub(crate) ground_writes: u64,
}

impl Default for WetMasks {
    fn default() -> Self {
        Self { slots: Default::default(), period: 0.1, ground_enabled: true, pending_contacts: 0, ground_writes: 0 }
    }
}

impl WetMasks {
    pub(crate) fn accept_ground_contacts(&mut self, fresh: u32) {
        // The asynchronous collision buffer is consumed on the next tick.
        let old = std::mem::replace(&mut self.pending_contacts, if self.ground_enabled { fresh } else { 0 });
        if !self.ground_enabled { return; }
        for (i, p) in crate::snow_contact::PROBES.iter().enumerate() {
            if old & (1 << i) == 0 || !self.slots[p.slot].enabled { continue; }
            for &rect in p.uv { self.slots[p.slot].accumulate(rect, 255); }
            self.ground_writes += 1;
        }
    }
    pub(crate) fn player_draw_mask(&self,frame:usize)->&[u8]{&self.slots[0].buffers[frame&1]}
    pub(crate) fn mask_nonzero(&self, slot: usize, frame: usize) -> usize {
        self.slots[slot].buffers[frame & 1].iter().filter(|&&v|v>0).count()
    }
    pub(crate) fn reset_actor_slots(&mut self) {
        self.pending_contacts = 0;
        // 0x37eaf4: enable and fill both buffers of all six masks with 0.
        // The global update period is not reset by that operation.
        for slot in &mut self.slots {slot.enable(true);slot.fill(0.);}
    }
    #[cfg(test)]
    pub(crate) fn slots_cleared(&self)->bool {
        self.slots.iter().all(|s|s.enabled&&s.buffers.iter().all(|b|b.len()==TEXELS&&b.iter().all(|v|*v==0)))
    }
    pub(crate) fn advance(&mut self, now: f32, frame: u64) {
        for mask in &mut self.slots { mask.advance(now, self.period, frame as usize & 1); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snow_fire_melt_changes_both_live_masks_without_filling_unmarked_texels() {
        let mut m=WetMask::default();
        m.fill(0.); m.buffers[0][0]=128; m.buffers[1][0]=8;
        m.add_uniform(-0.0625); assert_eq!([m.buffers[0][0],m.buffers[1][0],m.buffers[0][1]],[113,0,0]);
        m.add_uniform(1.); assert!(m.buffers.iter().all(|b| b.iter().all(|&v|v==255)));
    }

    #[test]
    fn snow_contact_increment_is_additive_double_buffered_and_bounded() {
        let mut wet=WetMasks::default();
        wet.accept_ground_contacts(1);
        assert_eq!(wet.ground_writes,0);
        wet.accept_ground_contacts(1);
        let at=30; // x=floor(.48*63), y=0 in left ankle rectangle
        for b in &wet.slots[0].buffers {assert_eq!((b[at],b[0]),(26,0));}
        wet.accept_ground_contacts(1);
        for b in &wet.slots[0].buffers {assert_eq!(b[at],52);}
        for _ in 0..20 {wet.accept_ground_contacts(1);}
        for b in &wet.slots[0].buffers {assert_eq!(b[at],255);}
        wet.ground_enabled=false; wet.accept_ground_contacts(1<<17);
        assert_eq!(wet.pending_contacts,0);
        assert_eq!(wet.mask_nonzero(1,0),0);
        wet.reset_actor_slots();
        assert_eq!(wet.mask_nonzero(0,0),0);
    }

    #[test]
    fn rectangle_updates_both_textures_and_moves_the_drying_probe() {
        let mut mask = WetMask::default();
        mask.paint([0.5, 0.5, 0.5, 1.]).unwrap();
        for pixels in &mask.buffers {
            assert_eq!(pixels.iter().filter(|v| **v == 255).count(), 33);
            assert_eq!(pixels[31 * EDGE + 31], 255);
            assert_eq!(pixels[63 * EDGE + 31], 255);
            assert_eq!(pixels[0], 0);
        }
        mask.advance(1., 0.1, 0);
        assert_eq!(mask.buffers[0][31 * EDGE + 31], 254);
        mask.enable(false);
        mask.paint([0., 0., 1., 1.]).unwrap();
        assert_eq!(mask.buffers[0][0], 0);
    }

    #[test]
    fn six_masks_keep_independent_buffers_and_decay_once_per_update() {
        let mut wet = WetMasks::default();
        wet.slots[0].fill(3. / 255.);
        wet.slots[5].fill(1.);
        wet.slots[5].enable(false);
        wet.period = 0.5;
        wet.advance(0.25, 1);
        assert_eq!(wet.slots[0].buffers[1], vec![3; TEXELS]);
        wet.advance(0.5, 2);
        assert_eq!(wet.slots[0].buffers[0], vec![2; TEXELS]);
        wet.advance(5., 3);
        assert_eq!(wet.slots[0].buffers[1], vec![0; TEXELS]);
        assert_eq!(wet.slots[5].buffers[1], vec![255; TEXELS]);
        wet.slots[5].enable(true);
        wet.advance(6., 4);
        assert_eq!(wet.slots[5].buffers[0], vec![254; TEXELS]);
    }
}

/// One receiver-oriented print submitted to the original rain/snow projection
/// manager. These are not billboards; the renderer needs a depth receiver and
/// the authored trench normal map, not a sprite/smoke texture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GroundPrint {
    pub center: [f32; 3],
    pub direction: [f32; 2],
    pub scales: [f32; 2],
    pub material_kind: u8,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct GroundPrints {
    pub entries: std::collections::VecDeque<GroundPrint>,
    pub submitted: u64,
}
impl GroundPrints {
    pub(crate) fn snow_disturb(&mut self, pos: [f32; 3], radius: f32, angle: f32) {
        if !(pos.iter().all(|v| v.is_finite()) && radius.is_finite() && angle.is_finite()) { return; }
        // BCAS20097 0x152e60: radius is radial displacement of the center.
        // It does not make a larger sprite or change the authored print size.
        let (s, c) = angle.sin_cos();
        let print = GroundPrint {
            center: [pos[0] + s * radius, pos[1] + 0.2, pos[2] + c * radius],
            direction: [s, c], scales: [0.8; 2], material_kind: 2,
        };
        // 0x3814b8 has 2560 slots; rotating end uses one sentinel slot.
        if self.entries.len() == 2559 { self.entries.pop_front(); }
        self.entries.push_back(print);
        self.submitted = self.submitted.wrapping_add(1);
    }
}
