// SPDX-License-Identifier: MPL-2.0
//! The presented frame for scripts: `Texture2D.ReadPixels` with no active
//! RenderTexture and `ScreenCapture.CaptureScreenshot`. The host serves
//! frame captures at its next present, so a read copies the most recent
//! completed capture and requests a newer one; screenshots are written when
//! their capture completes (Unity also writes them at the end of the frame).
use crate::native::{Engine, R, host as error};
use crysirror_core::image_processing::{ImageJob, ImageProcessState};
use crysirror_dotnet::clr::Runtime;
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct Captures {
    requested: bool,
    job: Option<ImageJob>,
    /// Top-down RGBA of the latest completed capture.
    latest: Option<([u32; 2], Arc<[u8]>)>,
    /// Screenshot paths (guest) and super-size factors awaiting a capture.
    screenshots: Vec<(String, u32)>,
    warned: bool,
}

impl Captures {
    /// The latest presented frame (top-down RGBA), and request a newer one.
    pub(crate) fn frame(&mut self) -> Option<([u32; 2], Arc<[u8]>)> {
        self.requested = true;
        self.latest.clone()
    }
    pub(crate) fn screenshot(&mut self, path: String, scale: u32) {
        self.requested = true;
        self.screenshots.push((path, scale.max(1)));
    }
    /// Whether a back-buffer read found no frame yet (reported once).
    pub(crate) fn first_miss(&mut self) -> bool {
        !std::mem::replace(&mut self.warned, true)
    }
}

fn scale_up(size: [u32; 2], rgba: &[u8], k: u32) -> ([u32; 2], Vec<u8>) {
    if k <= 1 {
        return (size, rgba.to_vec());
    }
    let (w, h) = (size[0] * k, size[1] * k);
    let mut out = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let s = (((y / k) * size[0] + x / k) * 4) as usize;
            let d = ((y * w + x) * 4) as usize;
            out[d..d + 4].copy_from_slice(&rgba[s..s + 4]);
        }
    }
    ([w, h], out)
}

/// Poll the capture in flight, write finished screenshots, and start a
/// requested capture.
pub(crate) fn present(e: &Engine, vm: &mut Runtime, services: &mut dyn crysirror_core::service::HostServices, client: crysirror_core::state::ClientId) -> R<()> {
    let mut c = e.captures.lock().map_err(|_| error("capture lock"))?;
    if let Some(job) = c.job.as_mut() {
        match job.poll().map_err(|err| error(format!("frame capture: {err}")))? {
            ImageProcessState::Pending => {}
            ImageProcessState::Ready(image) => {
                c.job = None;
                let frame = (image.size(), image.rgba());
                for (path, scale) in std::mem::take(&mut c.screenshots) {
                    let (size, rgba) = scale_up(frame.0, &frame.1, scale);
                    let png = crysirror_image::encode_png(&crysirror_image::ImageSurface { width: size[0], height: size[1], rgba }).map_err(|err| error(format!("screenshot {path}: {err}")))?;
                    // A refused write (read-only install folder) is reported, as
                    // Unity logs a failed screenshot without an exception.
                    match vm.host_file_system() {
                        Some(fs) => {
                            if let Err(err) = fs.write(&fs.full_path(&path), &png) {
                                e.warn(format!("ScreenCapture.CaptureScreenshot({path}): {err}"));
                            }
                        }
                        None => e.warn(format!("ScreenCapture.CaptureScreenshot({path}): no guest file system")),
                    }
                }
                c.latest = Some(frame);
            }
            ImageProcessState::Failed(err) => {
                c.job = None;
                e.warn(format!("frame capture failed: {err}"));
            }
        }
    }
    if c.requested && c.job.is_none() {
        c.requested = false;
        c.job = Some(services.begin_frame_capture(client).map_err(|err| error(format!("frame capture: {err}")))?);
    }
    Ok(())
}
