// SPDX-License-Identifier: MPL-2.0
//! Serialized files of a standalone player (`levelN`, `*.assets`, built-in
//! resources) and of loaded AssetBundles, read through the client's asset
//! capability. Objects decode through their own type tree, a tree harvested
//! from the installation's bundles, or one derived from managed metadata.
use crate::{SerializedFile, TreeRegistry, bundle::Bundle, managed::Fields, typetree::TypeTree};
use anyhow::{Context, Result, bail};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{AssetReader, ClientStorage},
};
use std::{collections::HashMap, sync::Arc};

/// A serialized object: the file index in [`Files`] and its path id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Source {
    pub file: usize,
    pub path_id: i64,
}

#[derive(Clone)]
pub(crate) struct LoadedFile {
    /// Lower-case lookup name: `level0`, `sharedassets0.assets`,
    /// `library/unity default resources`, or a bundle CAB name.
    pub name: String,
    pub file: Arc<SerializedFile>,
    /// Resolved indices of `file.externals`.
    externals: Vec<Option<usize>>,
    /// Owning bundle (for bundle CABs) in [`Files::bundles`].
    pub bundle: Option<usize>,
    /// Sibling streamed data (`.resS`/`.resource`) readers by name.
    pub streams: HashMap<String, Arc<dyn AssetReader>>,
}

pub(crate) struct LoadedBundle {
    pub path: String,
    pub files: Vec<usize>,
    pub unloaded: bool,
}

pub(crate) struct Files {
    storage: Arc<dyn ClientStorage>,
    data_dir: String,
    pub files: Vec<LoadedFile>,
    by_name: HashMap<String, usize>,
    pub bundles: Vec<LoadedBundle>,
    pub registry: TreeRegistry,
    scene_instances: HashMap<usize, Vec<usize>>,
    shader_catalog: Option<(usize, HashMap<String, crate::PPtr>)>,
}

pub(crate) fn key(name: &str) -> String {
    let lower = name.replace('\\', "/").to_ascii_lowercase();
    // `archive:/CAB-x/CAB-x` and bare CAB names refer to the same file.
    if let Some(rest) = lower.strip_prefix("archive:/") {
        return rest.rsplit('/').next().unwrap_or(rest).to_owned();
    }
    lower
}

impl Files {
    pub fn new(storage: Arc<dyn ClientStorage>, data_dir: &str, registry: TreeRegistry) -> Self {
        Self {
            storage,
            data_dir: data_dir.to_owned(),
            files: Vec::new(),
            by_name: HashMap::new(),
            bundles: Vec::new(),
            scene_instances: HashMap::new(),
            shader_catalog: None,
            registry,
        }
    }

    /// ScriptMapper (class 94) indexes included shaders across the player
    /// files. The index stores PPtrs, so lookup never scans shader bytecode.
    pub fn registered_shader(&mut self, name: &str) -> Result<Option<(usize, crate::PPtr)>> {
        if self.shader_catalog.is_none() {
            let managers = self.player_file("globalgamemanagers")?;
            let file = &self.files[managers].file;
            let mut catalog = HashMap::new();
            for info in file.objects.iter().filter(|o| o.class_id == 94) {
                let fields = self.decode(Source { file: managers, path_id: info.path_id })?;
                let entries = fields.fields("m_Shaders").and_then(|f| f.array("m_ObjectToName"))
                    .context("Unity ScriptMapper shader-name map")?;
                for value in entries {
                    let crate::managed::Value::Struct(pair) = value else { bail!("invalid ScriptMapper shader entry") };
                    let shader = pair.pptr("first").context("ScriptMapper shader PPtr")?;
                    let name = pair.string("second").context("ScriptMapper shader name")?;
                    if !shader.is_null() {
                        catalog.entry(name.to_owned()).or_insert(shader);
                    }
                }
            }
            self.shader_catalog = Some((managers, catalog));
        }
        Ok(self.shader_catalog.as_ref().and_then(|(file, entries)| entries.get(name).map(|p| (*file, *p))))
    }

    fn data_path(&self, name: &str) -> Result<VfsPath> {
        Ok(VfsPath::new(Mount::Asset, &format!("{}/{}", self.data_dir, name))?)
    }

    fn reader(&self, path: &VfsPath) -> Result<Arc<dyn AssetReader>> {
        self.storage
            .open_asset(path)
            .with_context(|| format!("open {}", path.relative()))
    }

    /// The player file `name` (relative to the data directory), opened once.
    pub fn player_file(&mut self, name: &str) -> Result<usize> {
        let k = key(name);
        if let Some(&i) = self.by_name.get(&k) {
            return Ok(i);
        }
        // Built-in resources live under `Resources/` in the data directory.
        let relative = match k.as_str() {
            "library/unity default resources" => "Resources/unity default resources".to_owned(),
            "resources/unity_builtin_extra" => "Resources/unity_builtin_extra".to_owned(),
            other => other.to_owned(),
        };
        let path = self.data_path(&relative)?;
        let source = self.reader(&path)?;
        let file = SerializedFile::open(source).with_context(|| format!("Unity file {name}"))?;
        let mut streams = HashMap::new();
        for suffix in [".resS", ".resource"] {
            let stream = format!("{relative}{suffix}");
            if let Ok(p) = self.data_path(&stream)
                && let Ok(r) = self.storage.open_asset(&p)
            {
                streams.insert(key(&stream).rsplit('/').next().unwrap_or("").to_owned(), r);
            }
        }
        Ok(self.push(k, file, None, streams))
    }

    fn push(
        &mut self,
        name: String,
        file: SerializedFile,
        bundle: Option<usize>,
        streams: HashMap<String, Arc<dyn AssetReader>>,
    ) -> usize {
        self.registry.add(&file);
        let externals = vec![None; file.externals.len()];
        let i = self.files.len();
        self.by_name.insert(name.clone(), i);
        self.files.push(LoadedFile { name, file: Arc::new(file), externals, bundle, streams });
        i
    }

    /// Allocate a fresh source namespace only while earlier scene objects are
    /// still live. Immutable serialized data and stream readers remain shared.
    pub fn scene_instance(&mut self, file: usize, busy: &std::collections::HashSet<usize>) -> usize {
        if !busy.contains(&file) { return file; }
        let aliases = self.scene_instances.entry(file).or_default();
        if let Some(i) = aliases.iter().find(|i| !busy.contains(i)) { return *i; }
        let i = self.files.len();
        self.files.push(self.files[file].clone());
        aliases.push(i);
        i
    }

    /// Open a UnityFS bundle at a guest asset path and register its CABs.
    pub fn open_bundle(&mut self, path: &VfsPath, bundle: Bundle) -> Result<usize> {
        let index = self.bundles.len();
        let mut files = Vec::new();
        let mut streams = HashMap::new();
        for node in bundle.nodes.iter().filter(|n| n.flags & 4 == 0) {
            streams.insert(key(&node.path), bundle.reader(node));
        }
        let mut parsed = Vec::new();
        let mut names = std::collections::HashSet::new();
        for node in bundle.nodes.iter().filter(|n| n.flags & 4 != 0) {
            let file = SerializedFile::open(bundle.reader(node))
                .with_context(|| format!("{} {}", path.relative(), node.path))?;
            let name = key(&node.path);
            if let Some(&old) = self.by_name.get(&name)
                && !self.files[old].bundle.is_some_and(|b| self.bundles[b].unloaded)
            {
                bail!("AssetBundle {} is already loaded ({name})", path.relative());
            }
            anyhow::ensure!(names.insert(name.clone()), "duplicate serialized file in bundle: {name}");
            parsed.push((name,file));
        }
        for (name,file) in parsed {
            files.push(self.push(name,file,Some(index),streams.clone()));
        }
        self.bundles.push(LoadedBundle { path: path.relative().to_owned(), files, unloaded: false });
        Ok(index)
    }

    pub fn unload_bundle(&mut self, index: usize) {
        if let Some(b) = self.bundles.get_mut(index) {
            b.unloaded = true;
            for &f in &b.files.clone() {
                let name = self.files[f].name.clone();
                if self.by_name.get(&name) == Some(&f) {
                    self.by_name.remove(&name);
                }
            }
        }
    }

    /// Resolve a PPtr's file id relative to `file`.
    pub fn resolve(&mut self, file: usize, file_id: i32) -> Result<Option<usize>> {
        if file_id == 0 {
            return Ok(Some(file));
        }
        let slot = usize::try_from(file_id - 1).context("negative Unity file id")?;
        if let Some(Some(i)) = self.files[file].externals.get(slot) {
            return Ok(Some(*i));
        }
        let name = self.files[file].file.external(file_id)?.to_owned();
        let k = key(&name);
        let found = if let Some(&i) = self.by_name.get(&k) {
            Some(i)
        } else if self.files[file].bundle.is_none() || !name.starts_with("archive:") {
            // Player files and built-in resources open on demand.
            self.player_file(&name).ok()
        } else {
            // A dependency bundle the game has not loaded (Unity reports null).
            None
        };
        if let Some(i) = found {
            self.files[file].externals[slot] = Some(i);
        }
        Ok(found)
    }

    pub fn info(&self, src: Source) -> Result<crate::ObjectInfo> {
        self.files[src.file]
            .file
            .object(src.path_id)
            .copied()
            .with_context(|| format!("Unity object {} missing in {}", src.path_id, self.files[src.file].name))
    }

    pub fn tree(&self, src: Source) -> Option<&TypeTree> {
        let f = &self.files[src.file].file;
        let info = f.object(src.path_id)?;
        if let Some(t) = f.tree(info) {
            return Some(t);
        }
        let ty = info.type_index.and_then(|i| f.types.get(i));
        self.registry.lookup(info.class_id, ty.and_then(|t| t.script_id))
    }

    pub fn script_id(&self, src: Source) -> Option<[u8; 16]> {
        let f = &self.files[src.file].file;
        let info = f.object(src.path_id)?;
        info.type_index.and_then(|i| f.types.get(i)).and_then(|t| t.script_id)
    }

    pub fn decode(&self, src: Source) -> Result<Fields> {
        let f = &self.files[src.file];
        let info = self.info(src)?;
        let tree = self.tree(src).with_context(|| {
            format!(
                "{} object {} (class {}) has no type tree",
                f.name, src.path_id, info.class_id
            )
        })?;
        let bytes = f.file.bytes(&info)?;
        let mut result = tree.decode_with(&bytes, &f.file.ref_types);
        if result.is_err()
            && f.file.tree(&info).is_none()
            && let Some(script) = self.script_id(src)
        {
            for alt in self.registry.alternates(script) {
                if let Ok(fields) = alt.decode_with(&bytes, &f.file.ref_types) {
                    result = Ok(fields);
                    break;
                }
            }
        }
        result.with_context(|| {
            let script = (info.class_id == 114 && bytes.len() >= 28)
                .then(|| {
                    let file_id = i32::from_le_bytes(bytes[16..20].try_into().ok()?);
                    let path_id = i64::from_le_bytes(bytes[20..28].try_into().ok()?);
                    let target = if file_id == 0 {
                        &f.file
                    } else {
                        let name = key(f.file.external(file_id).ok()?);
                        &self.files[*self.by_name.get(&name)?].file
                    };
                    let i = target.object(path_id)?;
                    let s = target.decode_using(i, &self.registry).ok()?;
                    Some(format!("{}.{}", s.string("m_Namespace").unwrap_or(""), s.string("m_ClassName").unwrap_or("")))
                })
                .flatten()
                .unwrap_or_default();
            let alternates = self.script_id(src).map_or(0, |id| self.registry.alternates(id).len());
            let shape: Vec<String> = tree.nodes.iter().filter(|n| n.level == 1).map(|n| format!("{}:{}", n.name, n.type_name)).collect();
            format!("{} object {} (class {} {script}; {alternates} alternate trees; fields {})", f.name, src.path_id, info.class_id, shape.join(","))
        })
    }

    /// Bytes of streamed data (`m_StreamData`/`m_Resource`) beside a file.
    pub fn stream(&self, file: usize, path: &str, offset: u64, size: u64) -> Result<Vec<u8>> {
        let f = &self.files[file];
        let name = key(path);
        let short = name.rsplit('/').next().unwrap_or(&name).to_owned();
        let reader = f
            .streams
            .get(&name)
            .or_else(|| f.streams.get(&short))
            .with_context(|| format!("stream {path} beside {}", f.name))?;
        let mut out = vec![0u8; usize::try_from(size)?];
        let mut done = 0;
        while done < out.len() {
            let n = reader
                .read_at(offset + done as u64, &mut out[done..])
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            anyhow::ensure!(n > 0, "truncated stream {path}");
            done += n;
        }
        Ok(out)
    }
}
