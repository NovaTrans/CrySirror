// SPDX-License-Identifier: MPL-2.0
use anyhow::{Result, ensure};
use crysirror_core::{
    path::VfsPath,
    service::{HostServices, MediaPhase, MediaRequest, MediaSourceOptions},
    state::ClientId,
};
use serde_json::json;

// Separate from the presenter's frozen image and brightness layers.
const MEDIA: u32 = 1;
const SCREEN: u32 = u32::MAX - 4;
const PICTURE: u32 = u32::MAX - 3;

pub struct Movie {
    path: String,
    surface: String,
    canvas: [u32; 2],
    shown: bool,
}

impl Movie {
    pub fn open(
        h: &mut dyn HostServices,
        client: ClientId,
        path: VfsPath,
        canvas: [u32; 2],
    ) -> Result<Self> {
        let reader = h.storage(client)?.open_read(&path)?;
        let surface = h.media_reader(
            client,
            MEDIA,
            reader,
            MediaSourceOptions {
                looping: false,
                audio: true,
                gain: 1.,
            },
        )?;
        Ok(Self {
            path: path.relative().to_owned(),
            surface: surface.relative().to_owned(),
            canvas,
            shown: false,
        })
    }

    /// The Ruby caller stays suspended until the decoder and movie clock finish.
    pub fn finished(&mut self, h: &mut dyn HostServices, client: ClientId) -> Result<bool> {
        let info = h.media_info(client, MEDIA)?;
        if matches!(
            info.phase,
            MediaPhase::Failed | MediaPhase::Stopped | MediaPhase::Ended
        ) {
            if self.shown {
                h.submit_engine(
                    client,
                    1,
                    &serde_json::to_vec(&json!({"layers":[
                        {"op":"remove","id":PICTURE},{"op":"remove","id":SCREEN}
                    ]}))?,
                )?;
            }
            h.media_request(client, MediaRequest::Remove { id: MEDIA })?;
            ensure!(
                info.phase == MediaPhase::Ended && info.published_frames > 0,
                "RGSS movie {:?} ended in {:?} with {} pictures",
                self.path,
                info.phase,
                info.published_frames
            );
            return Ok(true);
        }
        if !self.shown
            && info.published_frames > 0
            && let Some([w, hgt]) = info.size
        {
            let [cw, ch] = self.canvas;
            let x = (i64::from(cw) - i64::from(w)) / 2;
            let y = (i64::from(ch) - i64::from(hgt)) / 2;
            h.submit_engine(client, 1, &serde_json::to_vec(&json!({"layers":[
                {"op":"put","layer":{"id":SCREEN,"rect":[0,0,cw,ch],"order":[i32::MAX,i32::MAX-1],
                    "paint":{"kind":"solid","color":[0,0,0,255]}}},
                {"op":"put","layer":{"id":PICTURE,"rect":[x,y,w,hgt],"order":[i32::MAX,i32::MAX],
                    "paint":{"kind":"image","asset":self.surface}}}
            ]}))?)?;
            self.shown = true;
        }
        Ok(false)
    }
}
