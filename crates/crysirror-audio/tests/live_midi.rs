// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Live MIDI channels (`PlayMidiStream` + `MidiMessages`). The GM SoundFont
//! is user-supplied: set CRYSIRROR_MIDI_SOUNDFONT to a local .sf2 file.
use crysirror_audio::channels::ChannelAudio;
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{AudioParameters, AudioPreparePhase, AudioRequest, ClientStorage},
};
use crysirror_tasks::TaskPool;
use std::{sync::Arc, time::{Duration, Instant}};

struct Bank(Vec<u8>);
impl ClientStorage for Bank {
    fn read(&self, p: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        if p.relative() == "__midi/GeneralMidi.sf2" { Ok(self.0.clone()) } else { Err(crysirror_core::Error::NotFound) }
    }
    fn write_atomic(&self, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
    fn remove(&self, _: &VfsPath) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
    fn list(&self, _: Mount, _: &str) -> crysirror_core::Result<Vec<String>> {
        Ok(vec![])
    }
}

fn energy(a: &mut ChannelAudio, ms: u64) -> f32 {
    a.render(ms).unwrap();
    a.take_output().iter().map(|[l, r]| l * l + r * r).sum()
}

#[test]
fn live_channel_plays_queued_and_later_messages() {
    let Some(path) = std::env::var_os("CRYSIRROR_MIDI_SOUNDFONT") else {
        eprintln!("CRYSIRROR_MIDI_SOUNDFONT is not set; live MIDI rendering not exercised");
        return;
    };
    let storage = Arc::new(Bank(std::fs::read(path).unwrap()));
    let pool = TaskPool::new("live-midi", 1, 8).unwrap();
    let mut a = ChannelAudio::default();
    a.configure_preparation(pool, true);
    let play = AudioRequest::PlayMidiStream { channel: 5, parameters: AudioParameters { gain: 1., ..Default::default() } };
    assert!(a.submit(1, play.clone()).is_err(), "live channels open through preparation");
    let ticket = a.begin_preparation(1, play, storage).unwrap();
    // Messages sent while the SoundFont loads wait in the channel's queue.
    a.submit(1, AudioRequest::MidiMessages { channel: 5, messages: vec![vec![0xc0, 0], vec![0x90, 60, 110]] }).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while a.preparation(1, ticket).unwrap().phase == AudioPreparePhase::Pending {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(a.preparation(1, ticket).unwrap().phase, AudioPreparePhase::Ready);
    a.release_preparation(1, ticket).unwrap();
    assert!(a.is_playing(1, 5));
    let on = energy(&mut a, 200);
    assert!(on > 1.0, "note on is audible ({on})");
    eprintln!("live MIDI energy: note on {on}");
    // Note off (running status: 0x90 with velocity 0) and the release tail.
    a.submit(1, AudioRequest::MidiMessages { channel: 5, messages: vec![vec![60, 0]] }).unwrap();
    energy(&mut a, 2000);
    let off = energy(&mut a, 200);
    assert!(off < on * 0.01, "released note decays ({off} vs {on})");
    // A GM System On reset keeps the channel live; new notes still sound.
    a.submit(1, AudioRequest::MidiMessages { channel: 5, messages: vec![vec![0xf0, 0x7e, 0x7f, 0x09, 0x01, 0xf7], vec![0x99, 38, 120]] }).unwrap();
    assert!(energy(&mut a, 200) > 1.0, "drum after reset");
    a.submit(1, AudioRequest::Stop { channel: 5, fade_ms: 0. }).unwrap();
    assert!(a.submit(1, AudioRequest::MidiMessages { channel: 5, messages: vec![vec![0x90, 60, 1]] }).is_err());
}
