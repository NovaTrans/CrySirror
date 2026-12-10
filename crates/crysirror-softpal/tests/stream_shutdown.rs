use std::convert::Infallible;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use crysirror_softpal::mixer::Frame;
use crysirror_softpal::mixer::sound::streaming::{Decoder, StreamingSoundData};
use crysirror_softpal::mixer::sound::{PlaybackState, SoundData};

struct LiveDecoder {
    first_decode: Option<Sender<()>>,
    released: Sender<()>,
}

impl Decoder for LiveDecoder {
    type Error = Infallible;

    fn sample_rate(&self) -> u32 {
        48_000
    }
    fn num_frames(&self) -> usize {
        48_000 * 60
    }

    fn decode(&mut self) -> Result<Vec<Frame>, Infallible> {
        if let Some(tx) = self.first_decode.take() {
            tx.send(()).unwrap();
        }
        Ok(vec![Frame::ZERO; 256])
    }

    fn seek(&mut self, frame: usize) -> Result<usize, Infallible> {
        Ok(frame)
    }
}

impl Drop for LiveDecoder {
    fn drop(&mut self) {
        let _ = self.released.send(());
    }
}

#[test]
fn destroying_a_stream_releases_its_decoder_without_another_audio_callback() {
    let (started_tx, started) = mpsc::channel();
    let (released_tx, released) = mpsc::channel();
    let data = StreamingSoundData::from_decoder(LiveDecoder {
        first_decode: Some(started_tx),
        released: released_tx,
    });
    let (sound, handle) = data.into_sound().unwrap();
    started.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(matches!(
        released.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    drop(sound);
    assert_eq!(handle.state(), PlaybackState::Stopped);
    released.recv_timeout(Duration::from_secs(3)).unwrap();
}
