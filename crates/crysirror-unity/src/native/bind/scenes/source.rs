// SPDX-License-Identifier: MPL-2.0
use crate::native::{Engine, R, anyhow_err, host};
use std::collections::HashSet;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum SceneSource {
    Build(i32),
    Bundle { path: String, file: usize },
}
fn scene_stem(path: &str) -> &str {
    let file = path.rsplit('/').next().unwrap_or(path);
    file.strip_suffix(".unity").unwrap_or(file)
}
fn matches_path(path: &str, name: &str) -> bool {
    !name.is_empty()
        && (name == path
            || path.strip_suffix(".unity") == Some(name)
            || scene_stem(path) == name
            || path.rsplit('/').next() == Some(name))
}

impl SceneSource {
    pub(super) fn index(e: &Engine, i: i32) -> Option<Self> {
        e.build_scenes
            .get(usize::try_from(i).ok()?)
            .map(|_| Self::Build(i))
    }
    pub(super) fn named(e: &Engine, name: &str) -> R<Option<Self>> {
        let name = name.replace('\\', "/");
        let lower = name.to_ascii_lowercase();
        if let Some(i) = e
            .build_scenes
            .iter()
            .position(|p| matches_path(&p.replace('\\', "/").to_ascii_lowercase(), &lower))
        {
            return Ok(Some(Self::Build(i as i32)));
        }
        // BuildSettings names ignore case; names exported by scene bundles do not.
        // Resolve by manifest path and the matching BuildPlayer node of that
        // same bundle. Its .sharedAssets sibling contains prefabs and materials.
        let bundles = e.bundles()?;
        let files = e.files()?;
        let mut live = bundles
            .live
            .values()
            .filter(|b| !b.scenes.is_empty())
            .collect::<Vec<_>>();
        live.sort_by_key(|b| b.index);
        for bundle in live {
            for path in &bundle.scenes {
                if !matches_path(path, &name) {
                    continue;
                }
                let node = format!("buildplayer-{}", scene_stem(path).to_ascii_lowercase());
                let file = files.bundles[bundle.index]
                    .files
                    .iter()
                    .copied()
                    .find(|&i| files.files[i].name.rsplit('/').next() == Some(node.as_str()));
                if let Some(file) = file {
                    return Ok(Some(Self::Bundle {
                        path: path.clone(),
                        file,
                    }));
                }
            }
        }
        Ok(None)
    }
    pub(super) fn file(&self, e: &Engine) -> R<(String, i32, usize)> {
        match self {
            Self::Build(i) => {
                let path = e
                    .build_scenes
                    .get(*i as usize)
                    .cloned()
                    .ok_or_else(|| host(format!("invalid build scene {i}")))?;
                let file = e
                    .files()?
                    .player_file(&format!("level{i}"))
                    .map_err(anyhow_err)?;
                Ok((path, *i, file))
            }
            Self::Bundle { path, file } => Ok((path.clone(), -1, *file)),
        }
    }
}

/// Repeated additive loads of the same scene must not reassign the live objects
/// of the first instance. Source-local pointers of each instance use a distinct
/// namespace, while external asset pointers continue to share their assets.
pub(super) fn instance_file(e: &Engine, file: usize) -> R<usize> {
    let busy = {
        let loaded = e.loaded.lock().map_err(|_| host("loaded objects lock"))?;
        let w = e.world()?;
        let mut occupied = w
            .scenes
            .iter()
            .filter_map(|s| s.source_file)
            .collect::<HashSet<_>>();
        // Also preserve objects moved to DontDestroyOnLoad/a different scene.
        for (src, &id) in loaded.iter() {
            if let Some(crate::native::world::Kind::GameObject(go)) =
                w.objects.get(&id).map(|o| &o.kind)
                && go.scene != crate::native::loader::ASSET_SCENE
            {
                occupied.insert(src.file);
            }
        }
        occupied
    };
    Ok(e.files()?.scene_instance(file, &busy))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn streamed_names_preserve_case_and_match_the_manifest_path_or_short_name() {
        let path = "Assets/in-house/assetbundle/title/scene/Title_Load.unity";
        for name in [
            "Title_Load",
            "Title_Load.unity",
            "Assets/in-house/assetbundle/title/scene/Title_Load",
            path,
        ] {
            assert!(matches_path(path, name));
        }
        for name in [
            "title_load",
            "scene/Title_Load",
            "",
            "map_title",
            "Title_Load.sharedAssets",
        ] {
            assert!(!matches_path(path, name));
        }
    }
}
