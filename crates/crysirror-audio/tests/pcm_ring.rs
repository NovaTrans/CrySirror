// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Writable PCM ring channels (`PlayPcmRing` + `PcmRingWrite`): a streaming
//! sound buffer rewritten while it plays.
use crysirror_audio::channels::ChannelAudio;
use crysirror_core::service::{AudioParameters, AudioRequest};

fn level(a: &mut ChannelAudio, ms: u64) -> f32 {
    a.render(ms).unwrap();
    let out = a.take_output();
    out.iter().map(|[l, _]| l.abs()).sum::<f32>() / out.len().max(1) as f32
}

#[test]
fn ring_loops_and_plays_later_writes() {
    let mut a = ChannelAudio::default();
    let params = AudioParameters { gain: 1., looping: true, ..Default::default() };
    // one second of silence at 48 kHz, looping
    let play = AudioRequest::PlayPcmRing { channel: 3, rate: 48_000, frames: vec![[0.; 2]; 48_000], start_frame: 0, parameters: params };
    a.submit(1, play).unwrap();
    assert!(a.is_playing(1, 3));
    assert!(level(&mut a, 100) < 1e-6);
    // the owner fills the whole ring ahead of the cursor: now audible
    a.submit(1, AudioRequest::PcmRingWrite { channel: 3, offset: 0, frames: vec![[0.5; 2]; 48_000] }).unwrap();
    assert!(level(&mut a, 100) > 0.2);
    // it wraps past the end instead of stopping
    level(&mut a, 1500);
    assert!(a.is_playing(1, 3));
    let info = a.playback_info(1, 3).unwrap().unwrap();
    assert!(info.position_frames >= 48_000, "voice position counts frames played ({})", info.position_frames);
    // bounds
    assert!(a.submit(1, AudioRequest::PcmRingWrite { channel: 3, offset: 48_000, frames: vec![[0.; 2]] }).is_err());
    assert!(a.submit(1, AudioRequest::PcmRingWrite { channel: 3, offset: 0, frames: vec![[f32::NAN; 2]] }).is_err());
    a.submit(1, AudioRequest::Stop { channel: 3, fade_ms: 0. }).unwrap();
    assert!(a.submit(1, AudioRequest::PcmRingWrite { channel: 3, offset: 0, frames: vec![[0.; 2]] }).is_err());
}

#[test]
fn one_shot_ring_ends_at_its_end() {
    let mut a = ChannelAudio::default();
    let params = AudioParameters { gain: 1., ..Default::default() };
    let play = AudioRequest::PlayPcmRing { channel: 4, rate: 48_000, frames: vec![[0.5; 2]; 4_800], start_frame: 2_400, parameters: params };
    a.submit(1, play).unwrap();
    assert!(level(&mut a, 20) > 0.2);
    level(&mut a, 200);
    assert!(!a.is_playing(1, 4), "a non-looping ring stops at its end");
}
