//! The adapter's pack mount as an asset provider (gated probe).
//!
//! The tachie animation creates thousands of transient `lyc` frames; uploading
//! each frame (GPU texture, resident lease and encoded bytes) exhausted the
//! bounded image store on device. The adapter instead mounts the `pf8` pack in
//! the client's asset namespace once and every layer names its pack entry.
//!
//! This probe boots the real adapter against the sample pack and pins the three
//! answers the model depends on: before the mount a pack entry is not an asset,
//! after the mount the shared metadata answers its decoded extent, and the
//! runtime's cached asset capability (what the renderer reads through) sees the
//! entry after the boundary that follows the adapter's mount.
use crysirror_artemis::adapter;
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{FileSystem, HostServices};
use crysirror_core::state::ClientId;
use std::path::Path;

/// The `root.pfs` volumes the launcher would name, in mount order.
fn volumes(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(root)
        .expect("game directory listing")
        .filter_map(|item| item.ok()?.file_name().to_str().map(str::to_owned))
        .filter(|name| {
            name == "root.pfs"
                || name
                    .strip_prefix("root.pfs.")
                    .is_some_and(|suffix| {
                        !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())
                    })
        })
        .collect();
    names.sort();
    names
}

#[test]
fn test_mounted_pack_answers_pack_paths_for_the_adapter() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("test_mounted_pack_answers_pack_paths_for_the_adapter: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let volumes = volumes(Path::new(&root));
    assert!(
        volumes.first().is_some_and(|name| name == "root.pfs"),
        "the sample carries no `root.pfs`: {volumes:?}"
    );
    let writable = tempfile::tempdir().unwrap();
    let project: crysirror_runtime::Project = serde_json::from_value(serde_json::json!({
        "schema": 2,
        "name": "asset-provider",
        "content_revision": "1",
        "assets": "game",
        "canvas": [1280, 720],
        "clients": [{
            "name": "game",
            "game": "asset-provider",
            "adapter": "artemis",
            "config": {
                "profile": adapter::PROFILE,
                "boot": "system/first.iet",
                "canvas": [1280, 720],
                "fps": 60,
                "save_path": "savedata",
                "volumes": volumes,
            }
        }]
    }))
    .unwrap();
    let mut registry = crysirror_runtime::AdapterRegistry::default();
    adapter::register(&mut registry).unwrap();
    let mut runtime = crysirror_runtime::Runtime::with_asset_root(
        project,
        Path::new(&root),
        writable.path(),
        registry,
    )
    .unwrap();
    let client = ClientId(1);
    let entry = VfsPath::new(Mount::Asset, "image/bg/bg99b.png").unwrap();

    // Before the mount the pack entry is not an asset: the loose file is
    // absent and nothing publishes the pack's directory.
    assert!(
        runtime.host.read(client, &entry).is_err(),
        "an unmounted pack entry answered as a loose asset"
    );
    let unmounted_size = runtime
        .host
        .image_metadata(client)
        .expect("metadata handle")
        .size(entry.relative());
    assert!(
        unmounted_size.is_err(),
        "an unmounted pack entry had a size: {unmounted_size:?}"
    );
    assert!(
        runtime.assets.read_for(client, entry.relative()).is_err(),
        "the renderer's cached capability answered a pack entry before the mount"
    );

    // The first preparation step runs the adapter's mount, which opens the
    // volumes and publishes them as the client asset provider.
    assert!(
        !runtime.poll_vm_preparations().unwrap(),
        "the preparation step mounted but the machine still reports pending"
    );

    // The shared metadata decodes the pack entry: `lyc` takes the sheet size
    // from here.
    let size = runtime
        .host
        .image_metadata(client)
        .expect("metadata handle")
        .size(entry.relative())
        .expect("the mounted pack answers its entry size");
    assert!(size[0] > 0 && size[1] > 0, "decoded size {size:?}");

    // The runtime adopted the adapter's mount at the boundary: the capability
    // the renderer reads sprites through now sees the entry, with the same
    // bytes the provider answers.
    let bytes = runtime
        .assets
        .read_for(client, entry.relative())
        .expect("the renderer's cached capability sees the mounted pack");
    assert_eq!(
        bytes.as_ref(),
        runtime.host.read(client, &entry).expect("provider read").as_slice(),
        "the renderer read different bytes than the provider"
    );

    // A name no volume carries still misses; the adapter keeps that branch.
    assert!(
        runtime
            .host
            .image_metadata(client)
            .expect("metadata handle")
            .size("image/bg/white")
            .is_err(),
        "the absent white sheet resolved"
    );
}
