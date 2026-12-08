// SPDX-License-Identifier: MPL-2.0
//! CrySirror integrated CMVS/CVNS runtime adapter.
//!
//! Retains the complete CMVS/CVNS runtime (`crysirror-cmvs-native`, imported
//! from `Shizuku-in/cmvs-rs`) behind CrySirror-owned host services:
//! - Desktop/portable hosts execute on a single session worker over scoped
//!   [`crysirror_core::service::ClientStorage`] (local, NFS, or SMB) and
//!   publish RGBA8 frames + 48 kHz stereo pull-mode PCM to CrySirror.
//! - Nintendo Switch (`switch-deko3d`) and PlayStation Vita (`vita-gxm`)
//!   console sessions render through native GPU compositors (`deko3d` / `GXM`)
//!   and expose host-pulled 48 kHz stereo `i16` PCM.
#![deny(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

pub mod adapter;
#[cfg(any(feature = "vita-gxm", feature = "switch-deko3d"))]
pub mod console;
pub mod input;
pub mod storage;

use anyhow::{Result, bail, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    state::ClientId,
    vm::VmAdapter,
};
use crysirror_runtime::{AdapterRegistry, model::ClientSpec, runtime::VmFactory};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc};

/// Maximum logical frame pixel budget accepted in adapter configuration.
const MAX_SCREEN_PIXELS: u64 = 8_388_608;

/// Host-injected configuration for the integrated CMVS/CVNS runtime.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Optional client-relative asset subdirectory inside `Mount::Asset`.
    #[serde(default)]
    pub root: String,
    /// Optional explicit CMVS/CVNS build profile identifier (e.g. `cmvs-20160201`).
    /// When omitted, `crysirror_cmvs_native::profile::Registry::builtin()` identifies the build.
    #[serde(default)]
    pub profile: Option<String>,
    /// Optional text encoding override (`"auto"`, `"shift-jis"`, `"gbk"`, `"utf-8"`).
    #[serde(default)]
    pub encoding: Option<String>,
    /// Optional asset-relative font path inside `Mount::Asset`.
    #[serde(default)]
    pub default_font: Option<String>,
    /// Host-bound absolute font path injected by `integrated_roots::bind` / `bind_network`.
    #[serde(default)]
    pub font_file: Option<PathBuf>,
    /// Font face index within a TrueType/OpenType collection (`.ttc`).
    #[serde(default)]
    pub font_face_index: u32,
    /// Optional declared logical canvas size `[width, height]`.
    #[serde(default)]
    pub screen: Option<[u32; 2]>,
    /// Set only by a host that mounted a remote (`nfs://` or `smb://`) asset capability.
    #[serde(default)]
    pub remote: bool,
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        if !self.root.is_empty() {
            VfsPath::new(Mount::Asset, &self.root)?;
        }
        if let Some(font) = self.default_font.as_deref() {
            VfsPath::new(Mount::Asset, font)?;
        }
        if let Some(font_file) = self.font_file.as_deref() {
            ensure!(
                font_file.is_absolute(),
                "CMVS host font_file must be an absolute path"
            );
        }
        if let Some(encoding) = self.encoding.as_deref() {
            match encoding.trim().to_ascii_lowercase().as_str() {
                "" | "auto" | "shift-jis" | "shift_jis" | "sjis" | "gbk" | "utf-8" | "utf8" => {}
                other => bail!("unsupported CMVS text encoding: {other:?}"),
            }
        }
        if let Some(profile) = self.profile.as_deref() {
            ensure!(
                crysirror_cmvs_native::profile::Registry::builtin()
                    .resolve_profile(profile)
                    .is_some(),
                "unknown CMVS/CVNS profile id: {profile:?}"
            );
        }
        if let Some([w, h]) = self.screen {
            ensure!(
                (1..=8192).contains(&w)
                    && (1..=8192).contains(&h)
                    && u64::from(w) * u64::from(h) <= MAX_SCREEN_PIXELS,
                "CMVS screen size exceeds logical pixel budget"
            );
        }
        #[cfg(not(any(feature = "nfs", feature = "smb")))]
        ensure!(
            !self.remote,
            "enable CMVS nfs or smb feature for remote resources"
        );
        Ok(())
    }
}

struct Factory;

impl VmFactory for Factory {
    fn create(&self, id: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(
            spec.program.is_empty(),
            "CMVS integrated runtime executes native scripts from assets"
        );
        let config: Config = serde_json::from_value(spec.config.clone())?;
        Ok(Box::new(adapter::IntegratedVm::new(id, config)?))
    }
}

/// Register the integrated CMVS/CVNS runtime under adapter name `"cmvs"`.
pub fn register(registry: &mut AdapterRegistry) -> Result<()> {
    registry.register("cmvs", Arc::new(Factory))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::vm::VmAdapter;

    #[test]
    fn config_validation_rejects_bad_paths_profiles_and_encodings() {
        assert!(Config::default().validate().is_ok());
        assert!(
            Config {
                profile: Some("cmvs-20160201".into()),
                encoding: Some("shift-jis".into()),
                screen: Some([1280, 720]),
                ..Config::default()
            }
            .validate()
            .is_ok()
        );
        assert!(
            Config {
                root: "../escape".into(),
                ..Config::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            Config {
                profile: Some("nonexistent-profile".into()),
                ..Config::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            Config {
                encoding: Some("latin1".into()),
                ..Config::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            Config {
                screen: Some([0, 720]),
                ..Config::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            Config {
                font_file: Some(PathBuf::from("relative/font.ttf")),
                ..Config::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn adapter_rejects_framework_snapshots_visibly() {
        let mut vm = adapter::IntegratedVm::new(ClientId(1), Config::default()).unwrap();
        assert_eq!(vm.engine_id(), "cmvs");
        assert!(vm.preparation_pending());
        assert!(matches!(
            vm.snapshot(),
            Err(crysirror_core::Error::Unsupported(_))
        ));
        assert!(matches!(
            vm.restore(&[]),
            Err(crysirror_core::Error::Unsupported(_))
        ));
    }
}
