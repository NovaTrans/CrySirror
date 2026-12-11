// SPDX-License-Identifier: MPL-2.0
//! Visual Novel Maker on the shared web host (`crysirror-webhost`). The
//! game's own runtime (`data/SCRIPTS.js` or `development/*.js`), its engine
//! library `data/ENGINE.js` and the bundled libraries run on Boa as shipped;
//! `shim/gl.js`, evaluated right after ENGINE.js, replaces the engine's WebGL
//! layer (textures, frame buffers, shader effects, the batching renderer and
//! the frame loop) so every render task becomes a shared draw record and the
//! original GLSL runs as a layer program. `shim/live2d.js` stands in for the
//! page's Live2D libraries over `crysirror-puppet-live2d` (`live2d.rs`).
mod live2d;

use anyhow::{Context as _, Result};
use boa_engine::{Context, JsResult, JsValue};
use crysirror_core::{state::ClientId, vm::VmAdapter};
use crysirror_runtime::layer_presenter::Draw;
use crysirror_webhost::{AUDIO_SHIM, BROWSER_SHIM, Engine, NODE_SHIM, Page, WebAdapter, frame::FrameCache, host};
use serde::Deserialize;
use std::sync::Arc;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The page inside `root`: `index.html` (builds) or `GameOffline.html`
    /// (project/test folders).
    pub page: String,
    /// Folder holding the page.
    #[serde(default)]
    pub root: String,
    pub width: u32,
    pub height: u32,
}

/// The CrySirror replacement of ENGINE.js's WebGL layer.
pub const GL_SHIM: (&str, &str) = ("gl.js", include_str!("shim/gl.js"));
/// The CrySirror stand-in for the Live2D libraries (Cubism 2.1 and 4).
pub const LIVE2D_SHIM: (&str, &str) = ("live2d.js", include_str!("shim/live2d.js"));

/// The Live2D libraries a page loads, replaced by `LIVE2D_SHIM`.
pub fn replaced_library(src: &str) -> bool {
    let name = src.rsplit('/').next().unwrap_or(src).to_ascii_lowercase();
    ["live2d.min.js", "live2d_21.min.js", "live2dframework.js", "live2dframework_21.js", "live2dcubismcore.min.js"].contains(&name.as_str())
}

struct Vnm;
impl Engine for Vnm {
    fn id(&self) -> &'static str {
        "vnm"
    }
    fn profile(&self) -> &'static str {
        "vnm"
    }
    fn shims(&self) -> Vec<(&'static str, &'static str)> {
        vec![BROWSER_SHIM, NODE_SHIM, AUDIO_SHIM, LIVE2D_SHIM]
    }
    fn shim_dir_var(&self) -> &'static str {
        "CRYSIRROR_VNM_SHIM_DIR"
    }
    fn after_script(&self, base: &str) -> Option<(&'static str, &'static str)> {
        (base == "engine.js").then_some(GL_SHIM)
    }
    fn replaced_library(&self, src: &str) -> bool {
        replaced_library(src)
    }
    fn inline_scripts(&self) -> bool {
        true
    }
    fn new_state(&self) -> Box<dyn std::any::Any + Send> {
        Box::new(live2d::Live2d::default())
    }
    fn op(&self, op: &str, a: &[JsValue], ctx: &mut Context) -> Option<JsResult<JsValue>> {
        (op == "l2d").then(|| live2d::op(a, ctx))
    }
    fn frame_record(&self, b: &mut host::Bridge, cache: &mut FrameCache, rec: &host::DrawRec, index: usize, _programs: &[host::ProgramRec]) -> Result<Option<Draw>> {
        live2d::mesh_record(b, cache, rec, index)
    }
    fn frame_done(&self, b: &mut host::Bridge) {
        if let Ok(l) = b.ext_mut::<live2d::Live2d>() {
            l.clear_meshes();
        }
    }
}

struct Factory;
impl crysirror_runtime::runtime::VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &crysirror_runtime::model::ClientSpec) -> Result<Box<dyn VmAdapter>> {
        let config: Config = serde_json::from_value(spec.config.clone()).context("Visual Novel Maker configuration")?;
        let page = Page { root: config.root, file: config.page, width: config.width, height: config.height };
        Ok(Box::new(WebAdapter::new(client, Arc::new(Vnm), page)?))
    }
}
pub fn register(registry: &mut crysirror_runtime::AdapterRegistry) -> Result<()> {
    registry.register("vnm", Arc::new(Factory))
}
