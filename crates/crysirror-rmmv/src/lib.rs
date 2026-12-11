// SPDX-License-Identifier: MPL-2.0
//! RPG Maker MV and MZ on the shared web host (`crysirror-webhost`). The
//! game's own core scripts and plugins run on Boa; the PIXI APIs they use
//! are provided by `shim/pixi*.js`, and MZ's Effekseer runtime by the shared
//! Effekseer player (`effects.rs`, `efk_host.rs`).
pub mod effects;
mod efk_host;

use anyhow::{Context as _, Result};
use boa_engine::{Context, JsResult, JsValue};
use crysirror_core::{state::ClientId, vm::VmAdapter};
use crysirror_runtime::layer_presenter::Draw;
use crysirror_webhost::{AUDIO_SHIM, BROWSER_SHIM, Engine, NODE_SHIM, Page, WebAdapter, host};
use serde::Deserialize;
use std::sync::Arc;

pub use crysirror_webhost::entry_scripts;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Profile {
    Mv,
    Mz,
}
impl Profile {
    pub fn name(self) -> &'static str {
        match self {
            Profile::Mv => "mv",
            Profile::Mz => "mz",
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub profile: Profile,
    /// Folder holding index.html (`""` or `"www"`).
    #[serde(default)]
    pub root: String,
    pub width: u32,
    pub height: u32,
}

/// Libraries replaced by CrySirror's own implementations.
pub fn replaced_library(src: &str) -> bool {
    let name = src.rsplit('/').next().unwrap_or(src).to_ascii_lowercase();
    ["pixi.js", "pixi.min.js", "pixi-tilemap.js", "pixi-picture.js", "fpsmeter.js", "iphone-inline-video.browser.js", "effekseer.min.js", "vorbisdecoder.js", "pixi-filters.js"].contains(&name.as_str())
}

struct Rmmv(Profile);
impl Engine for Rmmv {
    fn id(&self) -> &'static str {
        "rmmv"
    }
    fn profile(&self) -> &'static str {
        self.0.name()
    }
    fn shims(&self) -> Vec<(&'static str, &'static str)> {
        let mut shims = vec![BROWSER_SHIM, NODE_SHIM, ("pixi.js", include_str!("shim/pixi.js")), AUDIO_SHIM];
        if self.0 == Profile::Mz {
            shims.push(("pixi5.js", include_str!("shim/pixi5.js")));
            shims.push(("mz.js", include_str!("shim/mz.js")));
        }
        shims
    }
    fn shim_dir_var(&self) -> &'static str {
        "CRYSIRROR_RMMV_SHIM_DIR"
    }
    fn after_script(&self, base: &str) -> Option<(&'static str, &'static str)> {
        (base == "rpg_core.js").then_some(("mv_core.js", include_str!("shim/mv_core.js")))
    }
    fn replaced_library(&self, src: &str) -> bool {
        replaced_library(src)
    }
    fn new_state(&self) -> Box<dyn std::any::Any + Send> {
        Box::new(effects::Effects::default())
    }
    fn op(&self, op: &str, a: &[JsValue], ctx: &mut Context) -> Option<JsResult<JsValue>> {
        (op == "efk").then(|| efk_host::efk_op(a, ctx))
    }
    fn frame_record(&self, b: &mut host::Bridge, cache: &mut crysirror_webhost::frame::FrameCache, rec: &host::DrawRec, index: usize, _programs: &[host::ProgramRec]) -> Result<Option<Draw>> {
        efk_host::mesh_record(b, cache, rec, index)
    }
    fn frame_done(&self, b: &mut host::Bridge) {
        if let Ok(efk) = b.ext_mut::<effects::Effects>() {
            efk.meshes.clear();
        }
    }
}

struct Factory;
impl crysirror_runtime::runtime::VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &crysirror_runtime::model::ClientSpec) -> Result<Box<dyn VmAdapter>> {
        let config: Config = serde_json::from_value(spec.config.clone()).context("RPG Maker MV/MZ configuration")?;
        let page = Page { root: config.root, file: "index.html".into(), width: config.width, height: config.height };
        Ok(Box::new(WebAdapter::new(client, Arc::new(Rmmv(config.profile)), page)?))
    }
}
pub fn register(registry: &mut crysirror_runtime::AdapterRegistry) -> Result<()> {
    registry.register("rmmv", Arc::new(Factory))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn index_html_script_order_and_replaced_libraries() {
        let html = r#"<html><body><script type="text/javascript" src="js/libs/pixi.js"></script>
<script src='js/rpg_core.js'></script><script type="text/javascript" src="js/main.js"></script></body></html>"#;
        let s = entry_scripts(html);
        assert_eq!(s, ["js/libs/pixi.js", "js/rpg_core.js", "js/main.js"]);
        assert!(replaced_library(&s[0]) && !replaced_library(&s[1]));
    }
}
