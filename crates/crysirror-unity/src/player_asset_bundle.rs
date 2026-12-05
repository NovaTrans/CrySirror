// SPDX-License-Identifier: MPL-2.0
//! Synchronous standalone AssetBundle operations on the game's scoped asset mount.
use crate::{
    PPtr, Reader, SerializedFile, bundle::Bundle, class_id, player_resources::managed_type,
};
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{AssetReader, ClientStorage},
};
use crysirror_dotnet::clr::{
    Error, ObjectRef, Runtime, Value, heap::RootedObject, runtime::MethodKey, value::ObjectData,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const TYPE: &str = "UnityEngine.AssetBundle";

struct Entry {
    name: String,
    ptr: PPtr,
}
struct Archive {
    file: SerializedFile,
    entries: Vec<Entry>,
}

// Class 142 serializes the preload table before the name -> AssetInfo map.
// Assets may refer to external serialized files, even in a single-file bundle.
fn archive(bundle: &Bundle) -> Result<Archive> {
    for node in bundle.nodes.iter().filter(|n| n.flags & 4 != 0) {
        let file = SerializedFile::open(bundle.reader(node))?;
        let Some(info) = file
            .objects
            .iter()
            .find(|o| o.class_id == class_id::ASSET_BUNDLE)
        else {
            continue;
        };
        ensure!(
            matches!(file.format, 17 | 21 | 22),
            "AssetBundle container format {}",
            file.format
        );
        let data = file.bytes(info)?;
        let mut r = Reader::new(&data);
        let _name = r.string()?;
        let preload = r.count(12)?;
        r.take(preload * 12)?;
        let count = r.count(24)?;
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            let name = r.string()?;
            let index = r.i32()?;
            let size = r.i32()?;
            ensure!(
                index >= 0 && size >= 0 && i64::from(index) + i64::from(size) <= preload as i64,
                "AssetBundle preload range"
            );
            entries.push(Entry {
                name,
                ptr: r.pptr64()?,
            });
        }
        return Ok(Archive { file, entries });
    }
    anyhow::bail!("UnityFS has no class 142 asset container")
}

impl Archive {
    fn entry(&self, name: &str) -> Option<&Entry> {
        self.entries
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(name))
            .or_else(|| {
                self.entries.iter().find(|e| {
                    let file = e.name.rsplit('/').next().unwrap_or(&e.name);
                    file.eq_ignore_ascii_case(name)
                        || file
                            .rsplit_once('.')
                            .is_some_and(|(stem, _)| stem.eq_ignore_ascii_case(name))
                })
            })
    }
}

fn text(vm: &Runtime, v: &Value) -> Result<String, Error> {
    String::from_utf16(&vm.string_value(v)?)
        .map_err(|_| Error::InvalidProgram("invalid AssetBundle name".into()))
}

fn guest_asset(name: &str) -> Result<VfsPath, Error> {
    let absolute = crate::player_paths::absolute(name)?;
    let root = absolute
        .get(..8)
        .filter(|s| s.eq_ignore_ascii_case("C:/game/"))
        .ok_or_else(|| Error::Unsupported("AssetBundle outside player asset mount".into()))?;
    VfsPath::new(Mount::Asset, &absolute[root.len()..]).map_err(|e| Error::Host(e.to_string()))
}

fn load(source: Arc<dyn AssetReader>, offset: u64, expected: u32) -> Result<Option<Archive>> {
    let len = source.len().map_err(|e| anyhow::anyhow!("{e}"))?;
    if offset >= len {
        return Ok(None);
    }
    // The enclosing file can have a prefix and a suffix. UnityFS has its own size.
    let mut head = [0u8; 512];
    let n = (len - offset).min(head.len() as u64) as usize;
    let mut got = 0;
    while got < n {
        let k = source
            .read_at(offset + got as u64, &mut head[got..n])
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        ensure!(k > 0 && k <= n - got, "short AssetBundle header");
        got += k;
    }
    let Some(fields) = head[..n]
        .strip_prefix(b"UnityFS\0")
        .and_then(|s| s.get(4..))
    else {
        return Ok(None);
    };
    let after_string = |s: &[u8]| s.iter().position(|&b| b == 0).map(|p| p + 1);
    let Some(fields) = after_string(fields).and_then(|n| fields.get(n..)) else {
        return Ok(None);
    };
    let Some(size) = after_string(fields).and_then(|n| fields.get(n..)?.get(..8)) else {
        return Ok(None);
    };
    let size = u64::from_be_bytes(size.try_into()?);
    if size == 0 || size > len - offset {
        return Ok(None);
    }
    let bundle = Bundle::open(crysirror_resource::io::subrange(source, offset, size)?)?;
    if expected != 0 && bundle.content_crc()? != expected {
        return Ok(None);
    }
    Ok(Some(archive(&bundle)?))
}

const MANIFEST: &str = "UnityEngine.AssetBundleManifest";

struct Manifest {
    names: std::collections::BTreeMap<i64, String>,
    variants: Vec<i64>,
    dependencies: HashMap<i64, Vec<i64>>,
}

impl Manifest {
    fn read(file: &SerializedFile, info: &crate::ObjectInfo) -> Result<Self> {
        use crate::managed::Value as Field;
        let fields = file.decode(info)?;
        let rows = |key| {
            fields
                .array(key)
                .with_context(|| format!("AssetBundleManifest {key}"))
        };
        fn pair(row: &Field) -> Result<&crate::managed::Fields> {
            match row {
                Field::Struct(v) => Ok(v),
                _ => anyhow::bail!("manifest pair"),
            }
        }
        let ids = |items: &[Field]| {
            items
                .iter()
                .map(|v| match v {
                    Field::Int(i) => Ok(*i),
                    _ => anyhow::bail!("manifest bundle ID"),
                })
                .collect::<Result<Vec<_>>>()
        };
        let mut names = std::collections::BTreeMap::new();
        for row in rows("AssetBundleNames")? {
            let row = pair(row)?;
            ensure!(
                names
                    .insert(
                        row.int("first").context("bundle ID")?,
                        row.string("second").context("bundle name")?.to_owned(),
                    )
                    .is_none(),
                "duplicate manifest bundle ID"
            );
        }
        let variants = ids(rows("AssetBundlesWithVariant")?)?;
        let mut dependencies = HashMap::new();
        for row in rows("AssetBundleInfos")? {
            let row = pair(row)?;
            let key = row.int("first").context("bundle info ID")?;
            let deps = row
                .fields("second")
                .and_then(|v| v.array("AssetBundleDependencies"))
                .context("bundle dependencies")?;
            ensure!(
                dependencies.insert(key, ids(deps)?).is_none(),
                "duplicate bundle info ID"
            );
        }
        ensure!(
            variants
                .iter()
                .chain(dependencies.values().flatten())
                .chain(dependencies.keys())
                .all(|id| names.contains_key(id)),
            "invalid manifest bundle IDs"
        );
        Ok(Self {
            names,
            variants,
            dependencies,
        })
    }
    fn names_for(&self, ids: &[i64]) -> Vec<String> {
        ids.iter()
            .filter_map(|id| self.names.get(id).cloned())
            .collect()
    }
}

struct LiveBundle {
    assets: HashMap<i64, RootedObject>,
    path: VfsPath,
    offset: u64,
    archive: Archive,
    _root: RootedObject,
}

fn host(err: anyhow::Error) -> Error {
    Error::Host(format!("{err:#}"))
}
pub(crate) fn install(vm: &mut Runtime, storage: Arc<dyn ClientStorage>) {
    let live = Arc::new(Mutex::new(HashMap::<ObjectRef, LiveBundle>::new()));
    for entry in ["LoadFromFile_Internal", "LoadFromFile"] {
        let bundles = live.clone();
        let storage = storage.clone();
        vm.bind(
            MethodKey::new(
                TYPE,
                entry,
                &["System.String", "System.UInt32", "System.UInt64"],
                true,
            ),
            move |vm, a| {
                if a[0].is_null() {
                    return Ok(Some(Value::Null));
                }
                let path = guest_asset(&text(vm, &a[0])?)?;
                let offset = a[2].as_i64()? as u64;
                let mut table = bundles
                    .lock()
                    .map_err(|_| Error::Host("asset bundle lock".into()))?;
                if table.values().any(|b| b.path == path && b.offset == offset) {
                    return Ok(Some(Value::Null));
                }
                let source = match storage.open_asset(&path) {
                    Ok(r) => r,
                    Err(crysirror_core::Error::NotFound) => return Ok(Some(Value::Null)),
                    Err(e) => {
                        return Err(Error::Io(format!("AssetBundle {}: {e}", path.relative())));
                    }
                };
                let Some(archive) = load(source, offset, a[1].as_i32()? as u32)
                    .with_context(|| format!("AssetBundle {}", path.relative()))
                    .map_err(host)?
                else {
                    return Ok(Some(Value::Null));
                };
                let ty = managed_type(vm, TYPE, None).map_err(host)?;
                let obj = vm.new_object(&ty)?;
                crate::player_objects::mark_native(vm, obj)?;
                table.insert(
                    obj,
                    LiveBundle {
                        path,
                        offset,
                        archive,
                        _root: vm.root(obj)?,
                        assets: HashMap::new(),
                    },
                );
                Ok(Some(Value::Object(obj)))
            },
        );
    }
    let bundles = live.clone();
    vm.bind(
        MethodKey::new(TYPE, "Contains", &["System.String"], false),
        move |vm, a| {
            let table = bundles
                .lock()
                .map_err(|_| Error::Host("asset bundle lock".into()))?;
            let b = table
                .get(&a[0].as_object()?)
                .ok_or_else(|| Error::InvalidHandle(TYPE.into()))?;
            Ok(Some(Value::I32(i32::from(
                b.archive.entry(&text(vm, &a[1])?).is_some(),
            ))))
        },
    );
    let bundles = live.clone();
    vm.bind(
        MethodKey::new(TYPE, "GetAllAssetNames", &[], false),
        move |vm, a| {
            let table = bundles
                .lock()
                .map_err(|_| Error::Host("asset bundle lock".into()))?;
            let b = table
                .get(&a[0].as_object()?)
                .ok_or_else(|| Error::InvalidHandle(TYPE.into()))?;
            Ok(Some(crate::player_bindings::string_array(
                vm,
                b.archive.entries.iter().map(|e| e.name.clone()),
            )?))
        },
    );
    let manifests = Arc::new(Mutex::new(HashMap::<ObjectRef, Manifest>::new()));
    let data = manifests.clone();
    let bundles = live.clone();
    vm.bind(
        MethodKey::new(
            TYPE,
            "LoadAsset_Internal",
            &["System.String", "System.Type"],
            false,
        ),
        move |vm, a| {
            let name = text(vm, &a[1])?;
            let ObjectData::Reflection {
                target: crysirror_dotnet::clr::value::RuntimeToken::Type(expected),
                ..
            } = vm.heap.get(a[2].as_object()?)?
            else {
                return Err(Error::InvalidProgram(
                    "AssetBundle.LoadAsset expected Type".into(),
                ));
            };
            let expected = expected.clone();
            let mut table = bundles
                .lock()
                .map_err(|_| Error::Host("asset bundle lock".into()))?;
            let b = table
                .get_mut(&a[0].as_object()?)
                .ok_or_else(|| Error::InvalidHandle(TYPE.into()))?;
            let Some(entry) = b.archive.entry(&name) else {
                return Ok(Some(Value::Null));
            };
            let ptr = entry.ptr;
            if ptr.is_null() {
                return Ok(Some(Value::Null));
            }
            if ptr.file_id != 0 {
                return Err(Error::Unsupported(format!(
                    "external AssetBundle asset {ptr:?}"
                )));
            }
            let info = b
                .archive
                .file
                .object(ptr.path_id)
                .ok_or_else(|| Error::InvalidHandle(format!("bundle asset {ptr:?}")))?;
            if info.class_id != 290 {
                return Err(Error::Unsupported(format!(
                    "AssetBundle.LoadAsset class {} ({name})",
                    info.class_id
                )));
            }
            let ty = managed_type(vm, MANIFEST, None).map_err(host)?;
            if !crate::player_resources::derives(vm, &ty, &expected).map_err(host)? {
                return Ok(Some(Value::Null));
            }
            if let Some(root) = b.assets.get(&ptr.path_id) {
                return Ok(Some(Value::Object(root.object())));
            }
            let manifest = Manifest::read(&b.archive.file, info).map_err(host)?;
            let obj = vm.new_object(&ty)?;
            crate::player_objects::mark_native(vm, obj)?;
            let mut manifests = data
                .lock()
                .map_err(|_| Error::Host("bundle manifest lock".into()))?;
            manifests.retain(|obj, _| vm.heap.is_live(*obj));
            manifests.insert(obj, manifest);
            b.assets.insert(ptr.path_id, vm.root(obj)?);
            Ok(Some(Value::Object(obj)))
        },
    );
    for method in [
        "GetAllAssetBundles",
        "GetAllAssetBundlesWithVariant",
        "GetDirectDependencies",
        "GetAllDependencies",
    ] {
        let data = manifests.clone();
        let params: &[&str] = if method.ends_with("Dependencies") {
            &["System.String"]
        } else {
            &[]
        };
        vm.bind(
            MethodKey::new(MANIFEST, method, params, false),
            move |vm, a| {
                let data = data
                    .lock()
                    .map_err(|_| Error::Host("bundle manifest lock".into()))?;
                let m = data
                    .get(&a[0].as_object()?)
                    .ok_or_else(|| Error::InvalidHandle(MANIFEST.into()))?;
                let names = match method {
                    "GetAllAssetBundles" => m.names.iter().map(|(_, s)| s.clone()).collect(),
                    "GetAllAssetBundlesWithVariant" => m.names_for(&m.variants),
                    _ => {
                        let name = text(vm, &a[1])?;
                        let mut seen = std::collections::HashSet::new();
                        let mut found = Vec::new();
                        if let Some((id, _)) =
                            m.names.iter().find(|(_, s)| s.eq_ignore_ascii_case(&name))
                        {
                            seen.insert(*id);
                            let mut pending = m.dependencies.get(id).cloned().unwrap_or_default();
                            pending.reverse();
                            while let Some(id) = pending.pop() {
                                if seen.insert(id) {
                                    found.push(id);
                                    if method == "GetAllDependencies" {
                                        if let Some(deps) = m.dependencies.get(&id) {
                                            pending.extend(deps.iter().rev())
                                        }
                                    }
                                }
                            }
                        }
                        m.names_for(&found)
                    }
                };
                Ok(Some(crate::player_bindings::string_array(
                    vm,
                    names.into_iter(),
                )?))
            },
        );
    }
    vm.bind(
        MethodKey::new(TYPE, "Unload", &["System.Boolean"], false),
        move |vm, a| {
            let obj = a[0].as_object()?;
            let mut table = live
                .lock()
                .map_err(|_| Error::Host("asset bundle lock".into()))?;
            let b = table
                .remove(&obj)
                .ok_or_else(|| Error::InvalidHandle(TYPE.into()))?;
            if a[1].as_i32()? != 0 {
                let mut data = manifests
                    .lock()
                    .map_err(|_| Error::Host("bundle manifest lock".into()))?;
                for root in b.assets.values() {
                    data.remove(&root.object());
                    vm.set_field(root.object(), "m_CachedPtr", Value::NativeInt(0))?;
                }
            }
            vm.set_field(obj, "m_CachedPtr", Value::NativeInt(0))?;
            Ok(None)
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::service::MemoryAssetReader;
    #[test]
    fn guest_paths_require_the_game_asset_mount() {
        assert_eq!(
            guest_asset("C:\\game\\Data/../abdata/main")
                .unwrap()
                .relative(),
            "abdata/main"
        );
        assert!(guest_asset("C:/elsewhere/file").is_err());
        assert!(guest_asset("../../secret").is_err());
        assert!(guest_asset("C:/gameX/secret").is_err());
    }
    #[test]
    #[ignore = "set UNITY_MANIFEST_BUNDLE to a retail UnityFS manifest"]
    fn installed_manifest_at_offset_keeps_native_names_and_dependencies() -> Result<()> {
        let path = std::env::var_os("UNITY_MANIFEST_BUNDLE").context("UNITY_MANIFEST_BUNDLE")?;
        let bytes = std::fs::read(path)?;
        let bundle = Bundle::open(Arc::new(MemoryAssetReader(bytes.clone().into())))?;
        let crc = bundle.content_crc()?;
        let offset = 37;
        let mut packaged = vec![0; offset];
        packaged.extend_from_slice(&bytes);
        packaged.extend_from_slice(&[0; 11]);
        let source = Arc::new(MemoryAssetReader(packaged.into()));
        assert!(load(source.clone(), offset as u64, crc ^ 1)?.is_none());
        let archive = load(source, offset as u64, crc)?.context("bundle")?;
        let ptr = archive
            .entry("AssetBundleManifest")
            .context("manifest entry")?
            .ptr;
        let obj = archive
            .file
            .object(ptr.path_id)
            .context("manifest object")?;
        assert_eq!(obj.class_id, 290);
        let manifest = Manifest::read(&archive.file, obj)?;
        assert!(!manifest.names.is_empty());
        let dependencies: usize = manifest.dependencies.values().map(Vec::len).sum();
        eprintln!(
            "{} bundle names, {} variants, {dependencies} direct edges, CRC {crc:08x}",
            manifest.names.len(),
            manifest.variants.len()
        );
        assert!(manifest.names_for(&manifest.variants).len() == manifest.variants.len());
        Ok(())
    }
    #[test]
    #[ignore = "set UNITY_DATA and UNITY_MANIFEST_BUNDLE to an installed Mono player"]
    fn installed_managed_api_loads_queries_and_unloads_manifest() -> Result<()> {
        struct Storage(Vec<u8>);
        impl ClientStorage for Storage {
            fn read(&self, p: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
                if p.relative() == "bundles/test" {
                    Ok(self.0.clone())
                } else {
                    Err(crysirror_core::Error::NotFound)
                }
            }
            fn write_atomic(&self, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
                Err(crysirror_core::Error::ReadOnly)
            }
            fn remove(&self, _: &VfsPath) -> crysirror_core::Result<()> {
                Err(crysirror_core::Error::ReadOnly)
            }
            fn list(&self, _: Mount, _: &str) -> crysirror_core::Result<Vec<String>> {
                Ok(vec![])
            }
        }
        let root = std::path::PathBuf::from(std::env::var_os("UNITY_DATA").context("UNITY_DATA")?)
            .join("Managed");
        let bytes = std::fs::read(
            std::env::var_os("UNITY_MANIFEST_BUNDLE").context("UNITY_MANIFEST_BUNDLE")?,
        )?;
        let mut vm = Runtime::new();
        if root.join("UnityEngine.AssetBundleModule.dll").is_file() {
            vm.load_assembly(&std::fs::read(root.join("UnityEngine.CoreModule.dll"))?)?;
            vm.load_assembly(&std::fs::read(
                root.join("UnityEngine.AssetBundleModule.dll"),
            )?)?
        } else {
            vm.load_assembly(&std::fs::read(root.join("UnityEngine.dll"))?)?
        };
        let module = managed_type(&vm, TYPE, None)?.assembly;
        crate::player_objects::install_identity(&mut vm);
        install(&mut vm, Arc::new(Storage(bytes)));
        let bundle_type = vm.find_type(module, TYPE)?;
        let manifest_type = vm.find_type(module, MANIFEST)?;
        let asm = vm.assembly(module)?;
        let token = asm
            .type_def(bundle_type.token)?
            .methods
            .iter()
            .find(|&&t| {
                asm.method(t).is_ok_and(|m| {
                    m.name == "LoadAsset"
                        && m.signature.generic_arity == 1
                        && m.signature.params.len() == 1
                })
            })
            .context("generic LoadAsset")?;
        let mut load_asset = crysirror_dotnet::clr::MethodHandle::new(module, *token);
        load_asset.method_args = (vec![manifest_type]).into();
        let names = vm.find_method(module, MANIFEST, "GetAllAssetBundles", 0)?;
        let unload = vm.find_method(module, TYPE, "Unload", 1)?;
        let path = Value::Object(vm.string("C:/game/bundles/test")?);
        for destroy in [false, true] {
            let bundle = vm
                .invoke_static(module, TYPE, "LoadFromFile", std::slice::from_ref(&path))?
                .context("bundle result")?;
            assert!(!bundle.is_null());
            assert_eq!(
                vm.invoke_static(module, TYPE, "LoadFromFile", std::slice::from_ref(&path))?,
                Some(Value::Null)
            );
            let name = Value::Object(vm.string("AssetBundleManifest")?);
            let args = [bundle.clone(), name];
            let asset = vm
                .invoke(load_asset.clone(), &args)?
                .context("asset result")?;
            assert_eq!(Some(asset.clone()), vm.invoke(load_asset.clone(), &args)?);
            let list = vm
                .invoke(names.clone(), std::slice::from_ref(&asset))?
                .context("bundle names")?;
            let ObjectData::Array { elements, .. } = vm.heap.get(list.as_object()?)? else {
                anyhow::bail!("expected String[]")
            };
            assert!(elements.iter().all(|v| vm.string_value(&v).is_ok()) && !elements.is_empty());
            vm.invoke(unload.clone(), &[bundle, Value::I32(i32::from(destroy))])?;
            let query = vm.invoke(names.clone(), std::slice::from_ref(&asset));
            assert_eq!(query.is_err(), destroy);
        }
        Ok(())
    }
}
