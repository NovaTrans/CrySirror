// SPDX-License-Identifier: MPL-2.0
//! SaveScreen freezes the selected component tree at the suspended script command.
use anyhow::{Result, bail};
use crysirror_core::{
    image_processing::{ImageJob, ImageProcessState, ImageResource},
    service::HostServices,
    state::ClientId,
};
use crysirror_tasks::{Task, TaskPool};
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Default)]
pub(crate) enum Capture {
    #[default]
    Idle,
    Requested {
        screen: u8,
        size: [u32; 2],
    },
    Rendering(ImageJob),
    Encoding(Task<Arc<[u8]>>),
}

impl Capture {
    pub fn poll(
        &mut self,
        screen: u8,
        size: [u32; 2],
        pool: &TaskPool,
    ) -> Result<Option<Arc<[u8]>>> {
        if let Self::Encoding(task) = self {
            if let Some(bytes) = task.try_take()? {
                *self = Self::Idle;
                return Ok(Some(bytes));
            }
        } else if let Some(image) = self.poll_image(screen, size)? {
            *self = Self::Encoding(pool.spawn(move |cancel| {
                cancel.check()?;
                Ok(
                    crysirror_formats_arc::livemaker::encode_gal(image.size(), &image.rgba())?
                        .into(),
                )
            })?);
        }
        Ok(None)
    }

    pub fn poll_image(
        &mut self,
        screen: u8,
        size: [u32; 2],
    ) -> Result<Option<Arc<dyn ImageResource>>> {
        match self {
            Self::Idle => *self = Self::Requested { screen, size },
            Self::Requested { .. } => {}
            Self::Rendering(job) => match job.poll()? {
                ImageProcessState::Pending => {}
                ImageProcessState::Failed(message) => bail!("LiveMaker screen capture: {message}"),
                ImageProcessState::Ready(image) => {
                    *self = Self::Idle;
                    return Ok(Some(image));
                }
            },
            Self::Encoding(_) => bail!("overlapping LiveMaker screenshot requests"),
        }
        Ok(None)
    }

    pub fn submit(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        canvas: [u32; 2],
        layers: impl Iterator<Item = Value>,
    ) -> Result<()> {
        let Self::Requested { size, .. } = *self else {
            return Ok(());
        };
        let base = json!({"id":0,"order":[i32::MIN,i32::MIN],"rect":[0,0,canvas[0],canvas[1]],"paint":{"kind":"solid","color":[0,0,0,255]}});
        let commands = if size == canvas {
            std::iter::once(json!({"op":"put","layer":base}))
                .chain(layers)
                .collect()
        } else {
            let mut tree = vec![base];
            for command in layers {
                let mut layer = command["layer"].clone();
                if layer["parent"].is_null() {
                    layer["parent"] = json!(0);
                }
                tree.push(layer);
            }
            vec![
                json!({"op":"put","layer":{"id":1,"rect":[0,0,size[0],size[1]],
                "paint":{"kind":"snapshot","size":canvas,"layers":tree}}}),
            ]
        };
        *self = Self::Rendering(host.begin_detached_layers_image(
            client,
            size,
            [i32::MAX; 2],
            &serde_json::to_vec(&commands)?,
        )?);
        Ok(())
    }
}
