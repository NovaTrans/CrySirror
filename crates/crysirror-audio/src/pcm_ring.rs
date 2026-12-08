// SPDX-License-Identifier: MPL-2.0
//! Writable PCM rings (`AudioRequest::PlayPcmRing`): a streaming sound
//! buffer whose frames the owner keeps rewriting while the voice plays, as
//! DirectSound applications write ahead of the play cursor. The mixer reads
//! the shared ring directly; writes land before the next rendered block.
use crate::decoder::AudioSource;
use anyhow::{Result, ensure};
use crysirror_core::service::MAX_PCM_FRAMES;
use std::sync::{Arc, Mutex};

type StereoFrame = [f32; 2];

pub(crate) struct PcmRing {
    frames: Mutex<Vec<StereoFrame>>,
}

fn check(frames: &[StereoFrame]) -> Result<()> {
    ensure!(frames.iter().flatten().all(|x| x.is_finite() && (-16.0..=16.0).contains(x)), "PCM ring samples");
    Ok(())
}

impl PcmRing {
    pub(crate) fn new(frames: Vec<StereoFrame>) -> Result<Arc<Self>> {
        ensure!(!frames.is_empty() && frames.len() <= MAX_PCM_FRAMES, "PCM ring frame count");
        check(&frames)?;
        Ok(Arc::new(Self { frames: Mutex::new(frames) }))
    }
    /// Overwrite from `offset`, wrapping at the end; at most one ring length.
    pub(crate) fn write(&self, offset: u32, data: &[StereoFrame]) -> Result<()> {
        check(data)?;
        let mut ring = self.frames.lock().map_err(|_| anyhow::anyhow!("PCM ring lock"))?;
        let len = ring.len();
        ensure!((offset as usize) < len && data.len() <= len, "PCM ring write range");
        for (i, f) in data.iter().enumerate() {
            ring[(offset as usize + i) % len] = *f;
        }
        Ok(())
    }
}

/// A voice over a ring from `start`; `looping` wraps, otherwise it ends at
/// the ring's end. It has no fixed length and never blocks.
pub(crate) fn source(ring: Arc<PcmRing>, rate: u32, start: u32, looping: bool) -> Result<Box<dyn AudioSource>> {
    ensure!((8000..=192_000).contains(&rate), "PCM ring sample rate");
    let len = ring.frames.lock().map_err(|_| anyhow::anyhow!("PCM ring lock"))?.len();
    ensure!((start as usize) < len, "PCM ring start");
    Ok(Box::new(RingSource { ring, rate, at: start as usize, looping, read: 0, ended: false }))
}

struct RingSource {
    ring: Arc<PcmRing>,
    rate: u32,
    at: usize,
    looping: bool,
    read: u64,
    ended: bool,
}

impl AudioSource for RingSource {
    fn channel_count(&self) -> Option<u16> {
        Some(2)
    }
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn frame_count(&self) -> Option<u64> {
        None
    }
    fn is_nonblocking(&self) -> bool {
        true
    }
    fn read_position(&self) -> Option<u64> {
        Some(self.read)
    }
    fn read(&mut self, out: &mut [StereoFrame]) -> Result<usize> {
        if self.ended {
            return Ok(0);
        }
        let ring = self.ring.frames.lock().map_err(|_| anyhow::anyhow!("PCM ring lock"))?;
        let len = ring.len();
        let mut n = 0;
        while n < out.len() {
            if self.at >= len {
                if !self.looping {
                    self.ended = true;
                    break;
                }
                self.at = 0;
            }
            let take = (out.len() - n).min(len - self.at);
            out[n..n + take].copy_from_slice(&ring[self.at..self.at + take]);
            self.at += take;
            n += take;
        }
        self.read += n as u64;
        Ok(n)
    }
    fn seek(&mut self, _frame: u64) -> Result<()> {
        anyhow::bail!("a PCM ring voice does not seek; start a new voice at the frame")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_and_sees_writes() {
        let ring = PcmRing::new(vec![[0.; 2]; 4]).unwrap();
        let mut s = source(ring.clone(), 8000, 2, true).unwrap();
        ring.write(3, &[[1.; 2], [2.; 2]]).unwrap();
        let mut out = [[9.; 2]; 6];
        assert_eq!(s.read(&mut out).unwrap(), 6);
        assert_eq!(out.map(|f| f[0]), [0., 1., 2., 0., 0., 1.]);
        let mut once = source(ring, 8000, 2, false).unwrap();
        assert_eq!(once.read(&mut out).unwrap(), 2);
        assert_eq!(once.read(&mut out).unwrap(), 0);
    }
}
