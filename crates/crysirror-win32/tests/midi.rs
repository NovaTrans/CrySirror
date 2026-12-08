// SPDX-License-Identifier: MPL-2.0
use crysirror_win32::winmm::*;

fn event(delta: u32, word: u32) -> Vec<u8> {
    [delta, 0, word].iter().flat_map(|v| v.to_le_bytes()).collect()
}

#[test]
fn caps_layouts() {
    let a = midi_out_caps(false, false);
    assert_eq!(a.len(), 52);
    assert_eq!(&a[8..36], b"Microsoft GS Wavetable Synth");
    assert_eq!(midi_out_caps(true, true).len(), 84);
}

#[test]
fn short_messages_keep_running_status() {
    let mut running = 0;
    assert_eq!(short_message(0x7f3c90, &mut running), Some(vec![0x90, 0x3c, 0x7f]));
    assert_eq!(short_message(0x0040, &mut running), Some(vec![0x90, 0x40, 0x00]));
    assert_eq!(short_message(0x05c0, &mut running), Some(vec![0xc0, 0x05]));
}

#[test]
fn stream_schedules_by_tempo_and_reports_positions() {
    let mut s = MidiStream::default();
    s.time_division = 480;
    s.tempo = 500_000; // 480 ticks = 500 ms
    let mut buf = event(0, 0x7f3c90);
    buf.extend(event(480, 0x4000_0000 | 0x003c80));
    buf.extend(event(240, 0x0100_0000 | 250_000)); // tempo doubles
    buf.extend(event(480, 0x003e90));
    s.queue(MidiHeader { address: 0x1000, data: buf }).unwrap();
    assert!(s.advance(10.).is_empty(), "paused");
    s.paused = false;
    assert_eq!(s.advance(10.), vec![StreamOutput::Message(vec![0x90, 0x3c, 0x7f])]);
    assert!(s.advance(480.).is_empty());
    let out = s.advance(20.);
    assert_eq!(out, vec![StreamOutput::Message(vec![0x80, 0x3c, 0]), StreamOutput::Position(0x1000, 12)]);
    // 240 ticks at 500 ms/quarter = 250 ms, then 480 ticks at 250 ms/quarter.
    assert!(s.advance(240.).is_empty());
    let out = s.advance(249.); // t = 999 ms
    assert!(out.is_empty(), "{out:?}");
    let out = s.advance(2.);
    assert_eq!(out, vec![StreamOutput::Message(vec![0x90, 0x3e, 0]), StreamOutput::Done(0x1000)]);
}
