// SPDX-License-Identifier: MPL-2.0
//! Prepare a Unity Mono assembly and its exact references on the asset worker.
//! The caller owns execution, Unity native bindings, and frame scheduling.
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::AssetReader,
};
use crysirror_dotnet::{
    MAX_ASSEMBLY_BYTES,
    clr::{ResourceLimits, Runtime, RuntimeConfig},
};
use std::{collections::VecDeque, sync::Arc};

/// Open the selected script DLL and its dependencies under one Managed directory.
/// The opener comes from the installed game's asset capability (loose or remote).
/// No managed method is invoked, and a failure drops the entire new domain.
pub fn load_script_domain(
    directory: &VfsPath,
    script: &str,
    config: RuntimeConfig,
    limits: ResourceLimits,
    open: impl FnMut(&VfsPath) -> Result<Arc<dyn AssetReader>>,
) -> Result<(Runtime, usize)> {
    load_player_domain(directory, script, &[], config, limits, open)
}

/// Scene scripts and build-time initialization methods can belong to DLLs
/// outside the transitive references of Assembly-CSharp.
pub(crate) const MANAGED_FACADES: &[&str] = &["System.dll", "System.Xml.dll"];

pub(crate) fn load_player_domain(
    directory: &VfsPath,
    script: &str,
    other_scripts: &[String],
    config: RuntimeConfig,
    limits: ResourceLimits,
    mut open: impl FnMut(&VfsPath) -> Result<Arc<dyn AssetReader>>,
) -> Result<(Runtime, usize)> {
    ensure!(
        directory.mount() == Mount::Asset,
        "Managed directory must be on the asset mount"
    );
    let mut vm = Runtime::with_game_config(config);
    vm.set_resource_limits(limits.clone())?;
    let mut remaining = limits.max_metadata_bytes.unwrap_or(usize::MAX);
    let mut load = |vm: &mut Runtime, filename: &str| -> Result<usize> {
        ensure!(
            !filename.is_empty()
                && filename != "."
                && filename != ".."
                && !filename.contains(['/', '\\', ':'])
                && !filename.chars().any(char::is_control),
            "invalid managed assembly filename"
        );
        let path = VfsPath::new(
            Mount::Asset,
            &format!("{}/{filename}", directory.relative()),
        )?;
        let reader = open(&path).with_context(|| format!("open {}", path.relative()))?;
        let limit = remaining
            .min(MAX_ASSEMBLY_BYTES)
            .min(limits.max_metadata_image_bytes.unwrap_or(usize::MAX));
        let bytes = crysirror_resource::read_all(reader.as_ref(), limit as u64)
            .with_context(|| format!("read {}", path.relative()))?;
        let id = vm
            .load_assembly(&bytes)
            .with_context(|| format!("load {}", path.relative()))?;
        remaining -= bytes.len();
        Ok(id)
    };

    let root = load(&mut vm, script)?;
    let mut pending = VecDeque::from([root]);
    for filename in other_scripts {
        let name = filename.strip_suffix(".dll").context("Unity script assembly extension")?;
        if !vm.assemblies().any(|(_, a)| a.name.eq_ignore_ascii_case(name)) {
            let id = load(&mut vm, filename)?;
            ensure!(vm.assembly(id)?.name.eq_ignore_ascii_case(name), "Unity script assembly name mismatch for {filename}");
            if MANAGED_FACADES.contains(&filename.as_str()) {
                vm.select_managed_framework_assembly(id)
                    .with_context(|| format!("select managed {filename}"))?;
            }
            pending.push_back(id);
        }
    }
    while let Some(id) = pending.pop_front() {
        let assembly = vm.assembly(id)?;
        let parent = assembly.name.clone();
        for reference in assembly.references.clone() {
            if vm.resolve_assembly_reference(id, reference.token).is_ok() {
                continue;
            }
            let identity = reference.identity()?;
            let dep = load(&mut vm, &format!("{}.dll", reference.name))
                .with_context(|| format!("{parent} requires {identity}"))?;
            let actual = vm.assembly(dep)?.identity()?;
            ensure!(
                actual == identity,
                "requested [{identity}], found [{actual}]"
            );
            pending.push_back(dep);
        }
    }
    Ok((vm, root))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::service::MemoryAssetReader;
    use crysirror_dotnet::clr::Value;

    const SCRIPT: &[u8] =
        include_bytes!("../../crysirror-dotnet/tests/fixtures/UnityScript.dll.bytes");
    const SHIM: &[u8] =
        include_bytes!("../../crysirror-dotnet/tests/fixtures/UnityEngine.TestShim.dll.bytes");

    #[test]
    fn resolves_game_dependencies_through_one_asset_root() {
        let directory = VfsPath::new(Mount::Asset, "Game_Data/Managed").unwrap();
        let mut opened = Vec::new();
        let (mut vm, root) = load_script_domain(
            &directory,
            "UnityScript.dll",
            RuntimeConfig::default(),
            ResourceLimits::default(),
            |path| {
                opened.push(path.relative().to_owned());
                let bytes = match path.relative() {
                    "Game_Data/Managed/UnityScript.dll" => SCRIPT,
                    "Game_Data/Managed/UnityEngine.TestShim.dll" => SHIM,
                    other => anyhow::bail!("unexpected read {other}"),
                };
                Ok(Arc::new(MemoryAssetReader(Arc::from(bytes))))
            },
        )
        .unwrap();
        assert_eq!(opened.len(), 2);
        assert_eq!(
            vm.invoke_static(root, "Fixtures.UnityCases", "RunManagedOnly", &[])
                .unwrap(),
            Some(Value::I32(579))
        );
    }

    #[test]
    fn rejects_wrong_identity_and_traversal() {
        let dir = VfsPath::new(Mount::Asset, "Managed").unwrap();
        let result = load_script_domain(
            &dir,
            "../bad.dll",
            RuntimeConfig::default(),
            ResourceLimits::default(),
            |_| panic!("escaped asset root"),
        );
        assert!(result.is_err());
        let result = load_script_domain(
            &dir,
            "UnityScript.dll",
            RuntimeConfig::default(),
            ResourceLimits::default(),
            |path| {
                let bytes = if path.relative() == "Managed/UnityScript.dll" {
                    SCRIPT
                } else {
                    include_bytes!("../../crysirror-dotnet/tests/fixtures/Fixture.dll.bytes")
                };
                Ok(Arc::new(MemoryAssetReader(Arc::from(bytes))))
            },
        );
        assert!(result.err().unwrap().to_string().contains("requested ["));
    }
}
