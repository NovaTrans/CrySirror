// SPDX-License-Identifier: MPL-2.0
//! ExtractFile, including the per-pattern cancel and persistent overwrite choices
//! in the v117 dispatcher at 0x18fbxx. Source paths are game catalog entries.
use crate::host_action::{Action, Actions, Reply};
use anyhow::{Context, Result};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{DesktopDialogKind, DesktopPath, DesktopSpecialFolder, HostServices},
    state::ClientId,
};
use crysirror_tasks::{Task, TaskPool};
use std::collections::{BTreeMap, VecDeque};

struct Entry {
    group: usize,
    source: VfsPath,
    filename: String,
}
fn enumerate(catalog: &BTreeMap<String, String>, patterns: &[String]) -> Result<VecDeque<Entry>> {
    let mut list = VecDeque::new();
    for (group, pattern) in patterns.iter().enumerate() {
        let path = pattern.replace('\\', "/").to_ascii_lowercase();
        let (dir, mask) = path.rsplit_once('/').unwrap_or(("", &path));
        if path.contains(':') || path.starts_with('/') || dir.split('/').any(|p| p == "..") {
            continue;
        }
        for (name, mounted) in catalog {
            let (parent, file) = name.rsplit_once('/').unwrap_or(("", name));
            if parent != dir
                || name.contains(':')
                || !crysirror_resource::dos_glob::matches(mask, file)
            {
                continue;
            }
            anyhow::ensure!(list.len() < 500_000, "LiveMaker export listing limit");
            list.push_back(Entry {
                group,
                source: VfsPath::new(Mount::Asset, mounted)?,
                filename: mounted.rsplit('/').next().unwrap_or(file).into(),
            });
        }
    }
    Ok(list)
}

#[derive(Default)]
pub(crate) struct Extraction {
    directory: Option<DesktopPath>,
    queue: VecDeque<Entry>,
    policy: Option<bool>,
    copied: bool,
    transfer: Option<Task<()>>,
}
impl Extraction {
    pub fn poll(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        font: &str,
        actions: &mut Actions,
        pool: &TaskPool,
        catalog: &BTreeMap<String, String>,
        patterns: &[String],
        confirm: bool,
        destination: Option<&str>,
    ) -> Result<Option<bool>> {
        if self.directory.is_none() {
            let path = destination.unwrap_or("").replace('\\', "/");
            let (action, suffix) = if destination.is_none() {
                (
                    Some(Action::Choose {
                        kind: DesktopDialogKind::Folder,
                        mask: String::new(),
                    }),
                    "",
                )
            } else if let Some(tail) = path.strip_prefix('{') {
                let Some((prefix, suffix)) = tail.split_once('}') else {
                    return Ok(Some(false));
                };
                let folder = if prefix.eq_ignore_ascii_case("Desktop") {
                    DesktopSpecialFolder::Desktop
                } else if prefix.eq_ignore_ascii_case("MyDocuments") {
                    DesktopSpecialFolder::Documents
                } else {
                    return Ok(Some(false));
                };
                (Some(Action::Folder(folder)), suffix.trim_start_matches('/'))
            } else {
                (None, path.trim_start_matches('/'))
            };
            let mut root = if let Some(action) = action {
                match actions.poll(host, client, font, action)? {
                    None => return Ok(None),
                    Some(Reply::Selected(Some(key))) => actions
                        .directory(&key)
                        .context("unregistered export directory")?,
                    _ => return Ok(Some(false)),
                }
            } else {
                DesktopPath {
                    mount: Mount::Save,
                    relative: "livemaker/exports".into(),
                }
            };
            if root.mount == Mount::Asset {
                return Ok(Some(false));
            }
            if !suffix.is_empty() {
                let Ok(relative) = VfsPath::new(root.mount, suffix) else {
                    return Ok(Some(false));
                };
                if !root.relative.is_empty() {
                    root.relative.push('/');
                }
                root.relative.push_str(relative.relative());
            }
            self.queue = enumerate(catalog, patterns)?;
            self.directory = Some(root);
            self.policy = (!confirm).then_some(true);
        }
        if let Some(task) = &mut self.transfer {
            if task.try_take()?.is_none() {
                return Ok(None);
            }
            self.transfer = None;
            self.copied = true;
            self.queue.pop_front();
        }
        let Some(entry) = self.queue.front() else {
            let result = self.copied;
            *self = Self::default();
            return Ok(Some(result));
        };
        let root = self.directory.as_ref().unwrap();
        let relative = if root.relative.is_empty() {
            entry.filename.clone()
        } else {
            format!("{}/{}", root.relative, entry.filename)
        };
        let target = VfsPath::new(root.mount, &relative)?;
        let storage = host.storage(client)?;
        if storage.exists(&target) {
            let overwrite = if let Some(choice) = self.policy {
                choice
            } else {
                let Some(Reply::Button(button)) = actions.poll(
                    host,
                    client,
                    font,
                    Action::Overwrite(entry.filename.clone()),
                )?
                else {
                    return Ok(None);
                };
                match button {
                    2 => {
                        let group = entry.group;
                        while self.queue.front().is_some_and(|e| e.group == group) {
                            self.queue.pop_front();
                        }
                        return Ok(None);
                    }
                    7 => false,
                    9 => {
                        self.policy = Some(false);
                        false
                    }
                    10 => {
                        self.policy = Some(true);
                        true
                    }
                    6 => true,
                    _ => anyhow::bail!("unknown overwrite choice {button}"),
                }
            };
            if !overwrite {
                self.queue.pop_front();
                return Ok(None);
            }
        }
        let source = entry.source.clone();
        self.transfer = Some(pool.spawn(move |cancel| {
            let reader = storage.open_read(&source)?;
            let data = crysirror_resource::read_all(
                reader.as_ref(),
                crysirror_core::limits::LARGE_ASSET_BYTES as u64,
            )?;
            cancel.check()?;
            Ok(storage.write_atomic(&target, &data)?)
        })?);
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::service::{FileSystem, InputFrame, buttons};
    use crysirror_runtime::{AdapterRegistry, Project, Runtime};
    use serde_json::json;
    use std::time::{Duration, Instant};

    #[test]
    fn wildcards_flatten_only_matching_siblings_and_honor_overwrite_answer() -> Result<()> {
        let temp = tempfile::tempdir()?;
        std::fs::create_dir(temp.path().join("sound"))?;
        std::fs::write(temp.path().join("sound/A.ogg"), b"first")?;
        std::fs::write(temp.path().join("sound/B.ogg"), b"second")?;
        let project: Project = serde_json::from_value(
            json!({"schema":2,"name":"export","content_revision":"1",
            "canvas":[160,80],"assets":"assets","clients":[{"name":"one","adapter":"crysirror-script-v1","game":"fixture"}]}),
        )?;
        let mut rt = Runtime::with_asset_root(
            project,
            temp.path(),
            &temp.path().join("state"),
            AdapterRegistry::default(),
        )?;
        let client = ClientId(1);
        let target = VfsPath::new(Mount::Save, "livemaker/exports/present/A.ogg")?;
        rt.host.write_atomic(client, &target, b"old")?;
        let catalog = BTreeMap::from([
            ("sound/a.ogg".into(), "sound/A.ogg".into()),
            ("sound/b.ogg".into(), "sound/B.ogg".into()),
            ("sound/sub/c.ogg".into(), "sound/sub/C.ogg".into()),
            ("sound/other.wav".into(), "sound/other.wav".into()),
        ]);
        let pool = TaskPool::new("extraction-test", 1, 2)?;
        let mut actions = Actions::default();
        let mut export = Extraction::default();
        let patterns = vec!["SOUND\\*.ogg".into()];
        let deadline = Instant::now() + Duration::from_secs(4);
        assert_eq!(
            export.poll(
                &mut rt.host,
                client,
                "default",
                &mut actions,
                &pool,
                &catalog,
                &patterns,
                true,
                Some("present")
            )?,
            None
        );
        assert_eq!(rt.host.read(client, &target)?, b"old");
        // Cancel skips this wildcard group, including its second file.
        rt.tick(
            16,
            InputFrame {
                buttons_pressed: buttons::ESCAPE,
                ..Default::default()
            },
        )?;
        loop {
            let result = export.poll(
                &mut rt.host,
                client,
                "default",
                &mut actions,
                &pool,
                &catalog,
                &patterns,
                true,
                Some("present"),
            )?;
            if let Some(copied) = result {
                assert!(!copied);
                break;
            }
            assert!(Instant::now() < deadline);
        }
        assert_eq!(rt.host.read(client, &target)?, b"old");
        let b = VfsPath::new(Mount::Save, "livemaker/exports/present/B.ogg")?;
        assert!(!rt.host.storage(client)?.exists(&b));
        loop {
            let result = export.poll(
                &mut rt.host,
                client,
                "default",
                &mut actions,
                &pool,
                &catalog,
                &patterns,
                false,
                Some("present"),
            )?;
            if let Some(copied) = result {
                assert!(copied);
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert_eq!(rt.host.read(client, &target)?, b"first");
        assert_eq!(rt.host.read(client, &b)?, b"second");
        assert_eq!(
            export.poll(
                &mut rt.host,
                client,
                "default",
                &mut actions,
                &pool,
                &catalog,
                &patterns,
                false,
                Some("../escape")
            )?,
            Some(false)
        );
        Ok(())
    }
}
