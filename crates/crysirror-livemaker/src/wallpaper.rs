// SPDX-License-Identifier: MPL-2.0
//! Await image preparation and then the OS result; polling never reissues a
//! desktop mutation. An unavailable presenter returns the native failure flag.
use anyhow::{Result, bail};
use crysirror_core::{
    Error,
    image_processing::{ImageInput, ImageJob, ImageProcessState, ImageResource},
    service::{
        DesktopRequest, DesktopRequestJob, DesktopRequestState, DesktopResponse, HostServices,
        WallpaperPlacement,
    },
    state::ClientId,
};
use std::sync::Arc;
#[derive(Default)]
pub(crate) enum Wallpaper {
    #[default]
    Idle,
    Loading(ImageJob),
    Applying(Box<dyn DesktopRequestJob>),
}
impl Wallpaper {
    pub fn begin_asset(
        &mut self,
        h: &mut dyn HostServices,
        client: ClientId,
        path: String,
        size: [u32; 2],
    ) -> Result<()> {
        let input = match h.published_image_resource(client, &path)? {
            Some(image) => ImageInput::Resource(image),
            None => ImageInput::Asset {
                path,
                size,
                fingerprint: None,
            },
        };
        *self = Self::Loading(
            h.image_metadata(client)?
                .begin_process(input, b"[]".as_slice().into())?,
        );
        Ok(())
    }
    pub fn submit(
        &mut self,
        h: &mut dyn HostServices,
        client: ClientId,
        image: Arc<dyn ImageResource>,
        screen: [u32; 2],
        placement: WallpaperPlacement,
    ) -> Result<Option<bool>> {
        let request = DesktopRequest::WallpaperImage {
            size: image.size(),
            rgba: image.rgba(),
            screen,
            placement,
        };
        match h.begin_desktop_request(client, request) {
            Ok(job) => {
                *self = Self::Applying(job);
                Ok(None)
            }
            Err(Error::Unsupported(_)) => {
                *self = Self::Idle;
                Ok(Some(false))
            }
            Err(e) => Err(e.into()),
        }
    }
    pub fn poll(
        &mut self,
        h: &mut dyn HostServices,
        client: ClientId,
        screen: [u32; 2],
        placement: WallpaperPlacement,
    ) -> Result<Option<bool>> {
        match self {
            Self::Idle => bail!("wallpaper requested without image"),
            Self::Loading(job) => match job.poll()? {
                ImageProcessState::Pending => Ok(None),
                ImageProcessState::Failed(_) => {
                    *self = Self::Idle;
                    Ok(Some(false))
                }
                ImageProcessState::Ready(image) => self.submit(h, client, image, screen, placement),
            },
            Self::Applying(job) => {
                let ok = match job.poll() {
                    Ok(DesktopRequestState::Pending) => return Ok(None),
                    Ok(DesktopRequestState::Ready(DesktopResponse::WallpaperChanged)) => true,
                    Ok(_) => bail!("unexpected wallpaper reply"),
                    Err(error) => {
                        log::warn!("LiveMaker wallpaper: {error}");
                        false
                    }
                };
                *self = Self::Idle;
                Ok(Some(ok))
            }
        }
    }
}
