// SPDX-License-Identifier: MPL-2.0
//! Seekable Standard MIDI File source. Both score and sound bank arrive as
//! client-scoped handles; synthesis stays on the audio preparation worker.
use crate::decoder::{AudioSource, StereoFrame};
use anyhow::{Context, Result, ensure};
use crysirror_core::service::AssetReader;
use rustysynth::{MidiFile, MidiFileSequencer, SoundFont, Synthesizer, SynthesizerSettings};
use std::sync::{Arc, Mutex};

const RATE: u32 = 44_100;
const BLOCK: usize = 512;

pub(crate) struct Bank {
    storage: Arc<dyn crysirror_core::service::ClientStorage>,
    font: Mutex<Option<Arc<SoundFont>>>,
}

impl Bank {
    pub(crate) fn new(storage: Arc<dyn crysirror_core::service::ClientStorage>) -> Self {
        Self {
            storage,
            font: Mutex::default(),
        }
    }

    pub(crate) fn font(&self) -> Result<Arc<SoundFont>> {
        let mut font = self
            .font
            .lock()
            .map_err(|_| anyhow::anyhow!("MIDI bank lock"))?;
        if let Some(value) = font.as_ref() {
            return Ok(value.clone());
        }
        let value = read_bank(&*self.storage)?;
        *font = Some(value.clone());
        Ok(value)
    }
}

impl crysirror_core::service::MidiBankPreparation for Bank {
    fn prepare(&self) -> crysirror_core::Result<()> {
        self.font()
            .map(|_| ())
            .map_err(|e| crysirror_core::Error::Io(format!("{e:#}")))
    }
}

pub(crate) fn read_bank(
    storage: &dyn crysirror_core::service::ClientStorage,
) -> Result<Arc<SoundFont>> {
    use crysirror_core::path::{Mount, VfsPath};
    let reader = storage
        .open_asset(&VfsPath::new(Mount::Asset, "__midi/GeneralMidi.sf2")?)
        .context("MIDI needs a configured General MIDI SoundFont")?;
    let bytes = crysirror_resource::read_all(&*reader, 64 << 20)?;
    Ok(Arc::new(
        SoundFont::new(&mut bytes.as_slice()).context("GM SoundFont")?,
    ))
}

pub(crate) fn open(score: &dyn AssetReader, font: Arc<SoundFont>) -> Result<Box<dyn AudioSource>> {
    let bytes = crysirror_resource::read_all(score, 4 << 20)?;
    let song = Arc::new(MidiFile::new(&mut bytes.as_slice()).context("MIDI score")?);
    let seconds = song.get_length();
    ensure!(
        seconds.is_finite() && (0.0..=3600.0).contains(&seconds),
        "MIDI duration limit"
    );
    let synth = Synthesizer::new(&font, &SynthesizerSettings::new(RATE as i32))?;
    let mut player = MidiFileSequencer::new(synth);
    player.play(&song, false);
    Ok(Box::new(Midi {
        player,
        song,
        position: 0,
        length: (seconds * f64::from(RATE)).ceil() as u64,
    }))
}

struct Midi {
    player: MidiFileSequencer,
    song: Arc<MidiFile>,
    position: u64,
    length: u64,
}
impl AudioSource for Midi {
    fn sample_rate(&self) -> u32 {
        RATE
    }
    fn channel_count(&self) -> Option<u16> {
        Some(2)
    }
    fn frame_count(&self) -> Option<u64> {
        Some(self.length)
    }
    fn read_position(&self) -> Option<u64> {
        Some(self.position)
    }
    fn read(&mut self, dst: &mut [StereoFrame]) -> Result<usize> {
        let count = dst.len().min((self.length - self.position) as usize);
        let (mut left, mut right) = ([0.0; BLOCK], [0.0; BLOCK]);
        for chunk in dst[..count].chunks_mut(BLOCK) {
            let n = chunk.len();
            self.player.render(&mut left[..n], &mut right[..n]);
            for (i, v) in chunk.iter_mut().enumerate() {
                *v = [left[i], right[i]];
            }
        }
        self.position += count as u64;
        Ok(count)
    }
    fn seek(&mut self, frame: u64) -> Result<()> {
        ensure!(frame <= self.length, "MIDI seek outside score");
        if frame < self.position {
            self.player.play(&self.song, false);
            self.position = 0;
        }
        let (mut left, mut right) = ([0.0; BLOCK], [0.0; BLOCK]);
        while self.position < frame {
            let n = (frame - self.position).min(BLOCK as u64) as usize;
            self.player.render(&mut left[..n], &mut right[..n]);
            self.position += n as u64;
        }
        Ok(())
    }
}
