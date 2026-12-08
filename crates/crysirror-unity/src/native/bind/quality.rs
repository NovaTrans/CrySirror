// SPDX-License-Identifier: MPL-2.0
use super::{on, props};
use crate::{
    managed::{Fields, Value as Field},
    native::{
        R, Shared,
        assets::{Files, Source},
        host,
    },
};
use anyhow::{Context, Result};
use crysirror_dotnet::clr::{Runtime, Value};

pub(super) const OWNER: &str = "UnityEngine.QualitySettings";

#[derive(Default, Debug, Clone)]
pub(crate) struct Quality {
    pub(super) file: Option<usize>,
    levels: Vec<Fields>,
    pub(super) active: Fields,
    current: usize,
    pub(crate) color_space: i32,
    queued_frames: i32,
}
impl Quality {
    pub(crate) fn from_player(files: &Files, file: usize) -> Result<Self> {
        let mut quality = Self {
            queued_frames: -1,
            ..Self::default()
        };
        let manager = |class| -> Result<Option<Fields>> {
            let Some(o) = files.files[file]
                .file
                .objects
                .iter()
                .find(|o| o.class_id == class)
            else {
                return Ok(None);
            };
            let src = Source {
                file,
                path_id: o.path_id,
            };
            if files.tree(src).is_none() {
                return Ok(None);
            }
            files.decode(src).map(Some)
        };
        if let Some(f) = manager(47)? {
            quality.file = Some(file);
            let raw = f
                .array("m_QualitySettings")
                .context("QualitySettings levels")?;
            for level in raw {
                let Field::Struct(fields) = level else {
                    anyhow::bail!("invalid quality level")
                };
                fields.string("name").context("quality level name")?;
                quality.levels.push(fields.clone());
            }
            if !quality.levels.is_empty() {
                let current = f.int("m_CurrentQuality").context("current quality level")?;
                quality.select(current.try_into()?)?;
            }
        }
        if let Some(f) = manager(129)? {
            quality.color_space = f.int("m_ActiveColorSpace").unwrap_or(0) as i32;
        }
        Ok(quality)
    }
    fn select(&mut self, index: usize) -> R<()> {
        let selected = self
            .levels
            .get(index)
            .ok_or_else(|| host(format!("quality level {index} is out of range")))?;
        self.active = selected.clone();
        self.current = index;
        Ok(())
    }
    /// `QualitySettings.shadows` of the active level (0 disables shadows).
    pub(crate) fn shadows(&self) -> i64 {
        self.active.int("shadows").unwrap_or(2)
    }
    pub(crate) fn real_time_probes(&self) -> bool {
        self.active.bool("realtimeReflectionProbes").unwrap_or(true)
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, OWNER, &["GetQualityLevel"], 0, true, |e, _, _| {
        Ok(Some(Value::I32(e.settings()?.quality.current as i32)))
    });
    on(vm, e, OWNER, &["SetQualityLevel"], 2, true, |e, _, a| {
        let mut settings = e.settings()?;
        let q = &mut settings.quality;
        if !q.levels.is_empty() {
            let index = (a[0].as_i32()?.max(0) as usize).min(q.levels.len() - 1);
            if q.current != index {
                q.select(index)?;
            }
        }
        Ok(None)
    });
    for (name, step) in [("IncreaseLevel", 1i64), ("DecreaseLevel", -1)] {
        on(vm, e, OWNER, &[name], 1, true, move |e, _, _| {
            let mut settings = e.settings()?;
            let q = &mut settings.quality;
            if !q.levels.is_empty() {
                let next = (q.current as i64 + step).clamp(0, q.levels.len() as i64 - 1) as usize;
                if next != q.current {
                    q.select(next)?;
                }
            }
            Ok(None)
        });
    }
    on(vm, e, OWNER, &["get_names"], 0, true, |e, vm, _| {
        let names = e
            .settings()?
            .quality
            .levels
            .iter()
            .filter_map(|f| f.string("name").map(str::to_owned))
            .collect::<Vec<_>>();
        Ok(Some(crate::player_bindings::string_array(
            vm,
            names.into_iter(),
        )?))
    });
    on(
        vm,
        e,
        OWNER,
        &["get_activeColorSpace", "get_desiredColorSpace"],
        0,
        true,
        |e, _, _| Ok(Some(Value::I32(e.settings()?.quality.color_space))),
    );
    on(
        vm,
        e,
        OWNER,
        &["get_maxQueuedFrames"],
        0,
        true,
        |e, _, _| Ok(Some(Value::I32(e.settings()?.quality.queued_frames))),
    );
    on(
        vm,
        e,
        OWNER,
        &["set_maxQueuedFrames"],
        1,
        true,
        |e, _, a| {
            e.settings()?.quality.queued_frames = a[0].as_i32()?;
            Ok(None)
        },
    );
}

pub(super) fn set(q: &mut Quality, path: &str, v: Field) {
    props::set_field(&mut q.active, path, v)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selecting_quality_applies_original_profile_and_restores_previous_defaults() {
        let level = |name: &str, lit: bool| {
            Fields(vec![
                ("name".into(), Field::String(name.into())),
                ("realtimeReflectionProbes".into(), Field::Bool(lit)),
            ])
        };
        let mut q = Quality {
            levels: vec![level("fast", false), level("full", true)],
            ..Default::default()
        };
        q.select(1).unwrap();
        assert!(q.real_time_probes());
        set(&mut q, "realtimeReflectionProbes", Field::Bool(false));
        q.select(0).unwrap();
        assert!(!q.real_time_probes());
        q.select(1).unwrap();
        assert!(q.real_time_probes());
        assert!(q.select(2).is_err());
        assert_eq!(q.active.string("name"), Some("full"));
    }
}
