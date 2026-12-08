//! Explicit, offline .NET deployment manifests for the interpreter host.
//!
//! NuGet restore, servicing downloads and apphost execution are separate tools.
//! A plan resolves real files and records framework/RID/version decisions before
//! any guest method runs. Framework selection does not replace the interpreter's
//! intrinsic implementation with the selected CoreCLR native runtime.
mod config;
pub mod json;
use crate::metadata::{native_image::NativeImagePolicy, AssemblyIdentity};
use crate::{Assembly, Error, ResourceLimits, Result, Runtime, RuntimeConfig, Value};
pub use config::{
    FrameworkRequest, FrameworkVersion, ResolvedFramework, RollForward, RuntimeConfiguration,
};
use json::Json;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeploymentLimits {
    pub max_config_bytes: usize,
    pub max_json_nodes: usize,
    pub max_assets: usize,
    pub max_frameworks: usize,
    pub max_probe_entries: usize,
    pub max_image_bytes: usize,
    pub max_total_image_bytes: usize,
}
impl Default for DeploymentLimits {
    fn default() -> Self {
        Self {
            max_config_bytes: 32 * 1024 * 1024,
            max_json_nodes: 1_000_000,
            max_assets: 100_000,
            max_frameworks: 32,
            max_probe_entries: 8192,
            max_image_bytes: 128 * 1024 * 1024,
            max_total_image_bytes: 512 * 1024 * 1024,
        }
    }
}
#[derive(Clone, Debug)]
pub struct DeploymentOptions {
    pub deps_file: Option<PathBuf>,
    pub runtime_config: Option<PathBuf>,
    pub probing_paths: Vec<PathBuf>,
    pub runtime_roots: Vec<PathBuf>,
    pub rid: String,
    pub use_runtime_graph: bool,
    pub roll_forward_to_prerelease: bool,
    pub native_images: NativeImagePolicy,
    pub limits: DeploymentLimits,
}
impl Default for DeploymentOptions {
    fn default() -> Self {
        Self {
            deps_file: None,
            runtime_config: None,
            probing_paths: Vec::new(),
            runtime_roots: Vec::new(),
            rid: current_rid(),
            use_runtime_graph: false,
            roll_forward_to_prerelease: false,
            native_images: NativeImagePolicy::IlFallback,
            limits: DeploymentLimits::default(),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AssetKind {
    Runtime,
    Native,
    Resources,
}
impl AssetKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Runtime => "runtime",
            Self::Native => "native",
            Self::Resources => "resources",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedAsset {
    pub package: String,
    pub kind: AssetKind,
    pub relative_path: String,
    pub path: PathBuf,
    pub rid: Option<String>,
    pub locale: Option<String>,
    pub assembly_version: Option<[u16; 4]>,
    pub file_version: Option<[u32; 4]>,
    pub manifest: PathBuf,
    pub framework: Option<String>,
}
#[derive(Clone, Debug)]
pub struct DeploymentPlan {
    pub entry: PathBuf,
    pub deps_file: Option<PathBuf>,
    pub runtime_config: Option<PathBuf>,
    pub rid: String,
    pub rid_fallbacks: Vec<String>,
    pub configuration: RuntimeConfiguration,
    pub frameworks: Vec<ResolvedFramework>,
    pub assets: Vec<ResolvedAsset>,
    pub decisions: Vec<String>,
    options: DeploymentOptions,
    runtime_assets: HashMap<String, usize>,
    processed_assets: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedDeployment {
    pub entry: usize,
    pub assemblies: Vec<(usize, PathBuf)>,
    pub redirects: Vec<(AssemblyIdentity, AssemblyIdentity)>,
}

pub fn read_bounded(path: &Path, maximum: usize) -> Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    if file.metadata()?.len() > maximum as u64 {
        return Err(Error::ResourceLimit(format!(
            "file {} exceeds byte budget",
            path.display()
        )));
    }
    let mut reader = file.take((maximum as u64).saturating_add(1));
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let count = reader.read(&mut chunk)?;
        if count == 0 {
            break;
        }
        if count > maximum.saturating_sub(bytes.len()) {
            return Err(Error::ResourceLimit(format!(
                "file {} grew beyond byte budget",
                path.display()
            )));
        }
        bytes
            .try_reserve(count)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        bytes.extend_from_slice(&chunk[..count]);
    }
    Ok(bytes)
}
pub(super) fn simple_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.contains(['/', '\\', ':', '\0'])
        || matches!(name, "." | "..")
        || Path::new(name).components().count() != 1
    {
        return Err(Error::BadImage(format!("unsafe deployment name {name:?}")));
    }
    Ok(())
}
fn relative(path: &str) -> Result<PathBuf> {
    if path.is_empty() || path.contains(['\\', ':', '\0']) {
        return Err(Error::BadImage(format!(
            "unsafe manifest asset path {path:?}"
        )));
    }
    let path = Path::new(path);
    if path.is_absolute() || !path.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(Error::BadImage(format!(
            "manifest asset path escapes its root: {}",
            path.display()
        )));
    }
    if path
        .to_string_lossy()
        .split('/')
        .any(|c| c.is_empty() || c == "." || c == "..")
    {
        return Err(Error::BadImage("empty/dot asset path component".into()));
    }
    Ok(path.into())
}
fn candidate(root: &Path, path: &Path) -> Result<Option<PathBuf>> {
    let full = root.join(path);
    match std::fs::canonicalize(&full) {
        Ok(full) => {
            let root = std::fs::canonicalize(root)?;
            if !full.starts_with(&root) {
                return Err(Error::BadImage(format!(
                    "asset symlink escapes deployment root: {}",
                    full.display()
                )));
            }
            if !full.is_file() {
                return Err(Error::BadImage(format!(
                    "asset is not a regular file: {}",
                    full.display()
                )));
            }
            Ok(Some(full))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}
pub fn current_rid() -> String {
    let os = match std::env::consts::OS {
        "windows" => "win",
        "macos" => "osx",
        "linux" => {
            if cfg!(target_env = "musl") {
                "linux-musl"
            } else {
                "linux"
            }
        }
        other => other,
    };
    let architecture = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("{os}-{architecture}")
}
pub fn portable_rid_fallbacks(rid: &str) -> Result<Vec<String>> {
    simple_name(rid)?;
    let (os, architecture) = rid
        .rsplit_once('-')
        .ok_or_else(|| Error::BadImage("portable RID must include architecture".into()))?;
    if !matches!(
        architecture,
        "x64" | "x86" | "arm" | "arm64" | "wasm" | "s390x" | "ppc64le" | "loongarch64" | "riscv64"
    ) {
        return Err(Error::Unsupported(format!(
            "unknown portable RID architecture {architecture}"
        )));
    }
    let mut result = vec![rid.to_string(), os.to_string()];
    match os {
        "win" => (),
        "linux-musl" => {
            result.push(format!("linux-{architecture}"));
            result.push("linux".into());
            result.push(format!("unix-{architecture}"));
            result.push("unix".into());
        }
        "linux" | "osx" | "freebsd" | "illumos" | "solaris" | "tvos" | "ios" | "maccatalyst" => {
            result.push(format!("unix-{architecture}"));
            result.push("unix".into());
        }
        "android" => {
            result.push(format!("linux-{architecture}"));
            result.push("linux".into());
            result.push(format!("unix-{architecture}"));
            result.push("unix".into());
        }
        "browser" | "wasi" => (),
        _ => {
            return Err(Error::Unsupported(format!(
                "nonportable RID {rid}; supply an explicit runtime graph"
            )))
        }
    }
    result.push("any".into());
    Ok(result)
}
fn version16(text: &str) -> Result<[u16; 4]> {
    let parts = text.split('.').collect::<Vec<_>>();
    if parts.len() != 4 {
        return Err(Error::BadImage(format!("invalid assemblyVersion {text}")));
    }
    let mut result = [0; 4];
    for (i, p) in parts.iter().enumerate() {
        result[i] = p
            .parse()
            .map_err(|_| Error::BadImage(format!("invalid assemblyVersion {text}")))?;
    }
    Ok(result)
}
fn version32(text: &str) -> Result<[u32; 4]> {
    let parts = text.split('.').collect::<Vec<_>>();
    if parts.len() != 4 {
        return Err(Error::BadImage(format!("invalid fileVersion {text}")));
    }
    let mut result = [0; 4];
    for (i, p) in parts.iter().enumerate() {
        result[i] = p
            .parse()
            .map_err(|_| Error::BadImage(format!("invalid fileVersion {text}")))?;
    }
    Ok(result)
}

impl DeploymentPlan {
    pub fn resolve(entry: impl AsRef<Path>, mut options: DeploymentOptions) -> Result<Self> {
        let entry = std::fs::canonicalize(entry)?;
        if !entry.is_file() {
            return Err(Error::Host("deployment entry must be a file".into()));
        }
        let base = entry
            .parent()
            .ok_or_else(|| Error::Host("deployment entry has no directory".into()))?;
        let auto = |suffix: &str| {
            let path = entry.with_extension(suffix);
            path.is_file().then_some(path)
        };
        let runtime_config = options
            .runtime_config
            .clone()
            .or_else(|| auto("runtimeconfig.json"))
            .map(std::fs::canonicalize)
            .transpose()?;
        let deps_file = options
            .deps_file
            .clone()
            .or_else(|| auto("deps.json"))
            .map(std::fs::canonicalize)
            .transpose()?;
        let mut configuration = match &runtime_config {
            Some(path) => RuntimeConfiguration::read(path, &options.limits)?,
            None => RuntimeConfiguration::default(),
        };
        if let Some(path) = &runtime_config {
            let development = path.with_extension("dev.json");
            if development.is_file() {
                let dev = RuntimeConfiguration::read(&development, &options.limits)?;
                configuration
                    .additional_probing_paths
                    .extend(dev.additional_probing_paths);
                for (name, value) in dev.properties {
                    configuration.properties.entry(name).or_insert(value);
                }
            }
        }
        for path in &configuration.additional_probing_paths {
            let architecture = options.rid.rsplit('-').next().unwrap_or("");
            let expanded = path
                .replace("|arch|", architecture)
                .replace("|tfm|", configuration.tfm.as_deref().unwrap_or(""));
            if expanded.contains('\0') {
                return Err(Error::BadImage("NUL in additional probing path".into()));
            }
            let path = PathBuf::from(expanded);
            options.probing_paths.push(if path.is_absolute() {
                path
            } else {
                base.join(path)
            });
        }
        if options.probing_paths.len() + options.runtime_roots.len()
            > options.limits.max_probe_entries
        {
            return Err(Error::ResourceLimit(
                "deployment probe root count exceeds limit".into(),
            ));
        }
        let frameworks = config::resolve_frameworks(
            &configuration,
            &options.runtime_roots,
            options.roll_forward_to_prerelease,
            &options.limits,
        )?;
        for framework in &frameworks {
            for (name, value) in &framework.configuration.properties {
                configuration
                    .properties
                    .entry(name.clone())
                    .or_insert_with(|| value.clone());
            }
        }
        let app_deps = deps_file
            .as_ref()
            .map(|path| {
                read_bounded(path, options.limits.max_config_bytes).and_then(|bytes| {
                    json::parse(
                        &bytes,
                        options.limits.max_config_bytes,
                        options.limits.max_json_nodes,
                    )
                })
            })
            .transpose()?;
        let rid_fallbacks = if options.use_runtime_graph {
            let graph = app_deps
                .as_ref()
                .ok_or_else(|| Error::BadImage("runtime graph requires deps.json".into()))?
                .required("runtimes")?;
            let mut fallbacks = vec![options.rid.clone()];
            simple_name(&options.rid)?;
            if let Some(values) = graph.get(&options.rid)? {
                for value in values.array()? {
                    let rid = value.string()?;
                    simple_name(rid)?;
                    if !fallbacks.iter().any(|v| v == rid) {
                        fallbacks.push(rid.into());
                    }
                }
            }
            fallbacks
        } else {
            portable_rid_fallbacks(&options.rid)?
        };
        let mut plan = Self {
            entry: entry.clone(),
            deps_file: deps_file.clone(),
            runtime_config,
            rid: options.rid.clone(),
            rid_fallbacks,
            configuration,
            frameworks,
            assets: Vec::new(),
            decisions: Vec::new(),
            runtime_assets: HashMap::default(),
            processed_assets: 0,
            options,
        };
        if let (Some(path), Some(deps)) = (deps_file, app_deps) {
            plan.read_assets(&path, &deps, None)?;
        }
        // Higher-level frameworks precede Microsoft.NETCore.App, as in hostfxr.
        let mut frameworks = plan.frameworks.clone();
        frameworks.sort_by_key(|f| f.name == "Microsoft.NETCore.App");
        for framework in frameworks {
            let path = framework
                .directory
                .join(format!("{}.deps.json", framework.name));
            if path.is_file() {
                let deps = json::parse(
                    &read_bounded(&path, plan.options.limits.max_config_bytes)?,
                    plan.options.limits.max_config_bytes,
                    plan.options.limits.max_json_nodes,
                )?;
                plan.read_assets(&path, &deps, Some(&framework.name))?;
            } else {
                plan.decisions.push(format!(
                    "framework {} {} has no deps manifest",
                    framework.name, framework.version
                ));
            }
        }
        Ok(plan)
    }
    fn read_assets(&mut self, manifest: &Path, deps: &Json, framework: Option<&str>) -> Result<()> {
        if self.rid_fallbacks.len() > self.options.limits.max_probe_entries {
            return Err(Error::ResourceLimit(
                "RID fallback count exceeds budget".into(),
            ));
        }
        let ranks: HashMap<String, usize> = self
            .rid_fallbacks
            .iter()
            .enumerate()
            .map(|(index, rid)| (rid.clone(), index))
            .collect();
        let runtime_target = deps.required("runtimeTarget")?;
        let target = match runtime_target {
            Json::String(text) => text.as_str(),
            _ => runtime_target.required("name")?.string()?,
        };
        let target_data = deps.required("targets")?.get(target)?.ok_or_else(|| {
            Error::BadImage(format!(
                "deps runtimeTarget {target} is absent from targets"
            ))
        })?;
        let libraries = deps.required("libraries")?;
        let base = manifest.parent().unwrap();
        for (package, data) in target_data.ordered_object()? {
            let library = libraries.get(package)?.ok_or_else(|| {
                Error::BadImage(format!("deps target {package} has no library record"))
            })?;
            let (package_name, package_version) = package
                .split_once('/')
                .ok_or_else(|| Error::BadImage("deps library key must be name/version".into()))?;
            simple_name(package_name)?;
            simple_name(package_version)?;
            let library_type = library.required("type")?.string()?;
            let package_path = match library.text("path")? {
                Some(path) => relative(path)?,
                None => relative(&format!(
                    "{}/{}",
                    package_name.to_ascii_lowercase(),
                    package_version.to_ascii_lowercase()
                ))?,
            };
            if let Some(dependencies) = data.get("dependencies")? {
                for (name, version) in dependencies.object()? {
                    simple_name(name)?;
                    simple_name(version.string()?)?;
                }
            }
            for kind in [AssetKind::Runtime, AssetKind::Native, AssetKind::Resources] {
                let mut selected: Vec<(&str, &Json, Option<&str>)> = Vec::new();
                // A RID-targeted self-contained manifest already contains its
                // chosen assets. Portable targets choose one RID per asset kind.
                if framework.is_none() && self.configuration.included_frameworks.is_empty() {
                    if let Some(targets) = data.get("runtimeTargets")? {
                        let mut best = usize::MAX;
                        for (path, value) in targets.ordered_object()? {
                            let asset_type = value.required("assetType")?.string()?;
                            let asset_rid = value.required("rid")?.string()?;
                            simple_name(asset_rid)?;
                            if !asset_type.eq_ignore_ascii_case(kind.as_str()) {
                                continue;
                            }
                            if let Some(&rank) = ranks.get(asset_rid) {
                                if rank < best {
                                    selected.clear();
                                    best = rank;
                                }
                                if rank == best {
                                    selected.push((path, value, Some(asset_rid)));
                                }
                            }
                        }
                    }
                }
                if selected.is_empty() {
                    if let Some(assets) = data.get(kind.as_str())? {
                        selected = assets
                            .ordered_object()?
                            .into_iter()
                            .map(|(p, v)| (p, v, None))
                            .collect();
                    }
                }
                for (asset, value, rid) in selected {
                    self.processed_assets =
                        self.processed_assets.checked_add(1).ok_or_else(|| {
                            Error::ResourceLimit("deployment asset counter overflow".into())
                        })?;
                    if self.processed_assets > self.options.limits.max_assets {
                        return Err(Error::ResourceLimit(
                            "deployment input asset count exceeds budget".into(),
                        ));
                    }
                    let path = relative(asset)?;
                    let filename = path
                        .file_name()
                        .and_then(|p| p.to_str())
                        .ok_or_else(|| Error::BadImage("asset filename is not Unicode".into()))?;
                    if filename == "_._" {
                        self.decisions.push(format!(
                            "{package} {} placeholder suppresses fallback",
                            kind.as_str()
                        ));
                        continue;
                    }
                    let locale = value.text("locale")?.map(str::to_string);
                    if let Some(locale) = &locale {
                        simple_name(locale)?;
                    }
                    if kind == AssetKind::Resources && locale.is_none() {
                        return Err(Error::BadImage(format!(
                            "resource asset {asset} has no locale"
                        )));
                    }
                    let assembly_version =
                        value.text("assemblyVersion")?.map(version16).transpose()?;
                    let file_version = value.text("fileVersion")?.map(version32).transpose()?;
                    let published = if kind == AssetKind::Resources {
                        PathBuf::from(locale.as_ref().unwrap()).join(filename)
                    } else {
                        PathBuf::from(filename)
                    };
                    let primary = if rid.is_some() && framework.is_none() {
                        path.clone()
                    } else {
                        published
                    };
                    let mut resolved = candidate(base, &primary)?;
                    if resolved.is_none() && library_type.eq_ignore_ascii_case("package") {
                        for root in &self.options.probing_paths {
                            if let Some(found) = candidate(root, &package_path.join(&path))? {
                                resolved = Some(found);
                                break;
                            }
                        }
                    }
                    let resolved=resolved.ok_or_else(||Error::Io(format!("deployment asset {package} {asset} ({}) not found in {} or configured package roots",kind.as_str(),base.display())))?;
                    let record = ResolvedAsset {
                        package: package.into(),
                        kind,
                        relative_path: asset.into(),
                        path: resolved,
                        rid: rid.map(str::to_string),
                        locale,
                        assembly_version,
                        file_version,
                        manifest: manifest.to_owned(),
                        framework: framework.map(str::to_string),
                    };
                    self.admit_asset(record)?;
                }
            }
        }
        Ok(())
    }
    fn admit_asset(&mut self, asset: ResolvedAsset) -> Result<()> {
        if self.assets.len() >= self.options.limits.max_assets {
            return Err(Error::ResourceLimit(
                "deployment asset limit exceeded".into(),
            ));
        }
        if asset.kind == AssetKind::Runtime {
            let name = asset
                .path
                .file_stem()
                .and_then(|p| p.to_str())
                .unwrap_or("")
                .trim_end_matches(".ni")
                .to_ascii_lowercase();
            if let Some(&index) = self.runtime_assets.get(&name) {
                let old = &self.assets[index];
                if old.path.file_name() != asset.path.file_name() {
                    return Err(Error::TypeLoad(format!(
                        "deployment assembly {name} has conflicting file extensions"
                    )));
                }
                let old_version = (
                    old.assembly_version.unwrap_or([0; 4]),
                    old.file_version.unwrap_or([0; 4]),
                );
                let new_version = (
                    asset.assembly_version.unwrap_or([0; 4]),
                    asset.file_version.unwrap_or([0; 4]),
                );
                if new_version >= old_version {
                    self.decisions.push(format!("assembly {name}: selected {} over {} by assemblyVersion/fileVersion and manifest order",asset.path.display(),old.path.display()));
                    self.assets[index] = asset;
                } else {
                    self.decisions.push(format!(
                        "assembly {name}: retained {} over older {}",
                        old.path.display(),
                        asset.path.display()
                    ));
                }
                return Ok(());
            }
            self.runtime_assets.insert(name, self.assets.len());
        }
        self.assets.push(asset);
        Ok(())
    }
    /// Construct a fresh runtime so failed validation/admission cannot expose a
    /// partially configured caller-owned runtime. No guest initializers run.
    pub fn create_runtime(
        &self,
        config: RuntimeConfig,
        limits: ResourceLimits,
    ) -> Result<(Runtime, LoadedDeployment)> {
        let mut runtime = Runtime::with_config(config);
        runtime.set_resource_limits(limits)?;
        let loaded = self.load_into_empty(&mut runtime)?;
        Ok((runtime, loaded))
    }
    pub fn load_into_empty(&self, runtime: &mut Runtime) -> Result<LoadedDeployment> {
        if runtime.assemblies().next().is_some() {
            return Err(Error::Host("deployment requires an empty Runtime; use create_runtime for transactional ownership".into()));
        }
        let mut images: Vec<(PathBuf, Vec<u8>, Assembly)> = Vec::new();
        let mut pending = VecDeque::from([self.entry.clone()]);
        let mut visited = HashSet::new();
        let mut redirects = Vec::new();
        let mut total = 0usize;
        let mut identity_cache = HashMap::<PathBuf, AssemblyIdentity>::new();
        let runtime_assets = self
            .assets
            .iter()
            .filter(|asset| asset.kind == AssetKind::Runtime)
            .map(|asset| {
                (
                    asset
                        .path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .trim_end_matches(".ni")
                        .to_ascii_lowercase(),
                    asset,
                )
            })
            .collect::<HashMap<_, _>>();
        pending.extend(
            self.assets
                .iter()
                .filter(|asset| asset.kind == AssetKind::Resources)
                .map(|asset| asset.path.clone()),
        );
        while let Some(path) = pending.pop_front() {
            if !visited.insert(path.clone()) {
                continue;
            }
            let bytes = read_bounded(&path, self.options.limits.max_image_bytes)?;
            total = total.checked_add(bytes.len()).ok_or_else(|| {
                Error::ResourceLimit("deployment image byte counter overflow".into())
            })?;
            if total > self.options.limits.max_total_image_bytes {
                return Err(Error::ResourceLimit(
                    "deployment total image bytes exceed budget".into(),
                ));
            }
            let assembly = Assembly::parse_for_execution(&bytes)?;
            assembly
                .native_image_info()?
                .enforce(self.options.native_images)?;
            let identity = assembly.identity()?;
            identity_cache.insert(path.clone(), identity.clone());
            let asset_name = path
                .file_stem()
                .and_then(|p| p.to_str())
                .unwrap_or("")
                .trim_end_matches(".ni")
                .to_ascii_lowercase();
            if let Some(asset) = runtime_assets
                .get(&asset_name)
                .filter(|asset| asset.path == path)
            {
                if asset
                    .assembly_version
                    .is_some_and(|version| version != identity.version)
                {
                    return Err(Error::TypeLoad(format!(
                        "deps assemblyVersion differs from actual identity: {}",
                        path.display()
                    )));
                }
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .trim_end_matches(".ni");
                if !identity.name.eq_ignore_ascii_case(stem) {
                    return Err(Error::TypeLoad(format!(
                        "deployment filename {stem} differs from assembly name {}",
                        identity.name
                    )));
                }
            }
            for reference in &assembly.references {
                let requested = reference.identity()?;
                if runtime.resolve_assembly_identity(&requested).is_ok() {
                    continue;
                }
                let asset = runtime_assets.get(&requested.name).ok_or_else(|| {
                    Error::TypeLoad(format!(
                        "deployment has no selected runtime asset for {requested}"
                    ))
                })?;
                let actual = if let Some(identity) = identity_cache.get(&asset.path) {
                    identity.clone()
                } else {
                    let identity = Assembly::parse_for_execution(&read_bounded(
                        &asset.path,
                        self.options.limits.max_image_bytes,
                    )?)?
                    .identity()?;
                    identity_cache.insert(asset.path.clone(), identity.clone());
                    identity
                };
                if requested.name != actual.name
                    || requested.culture != actual.culture
                    || requested.public_key_token != actual.public_key_token
                    || requested.content_type != actual.content_type
                    || actual.version < requested.version
                {
                    return Err(Error::TypeLoad(format!(
                        "selected deployment identity {actual} cannot satisfy {requested}"
                    )));
                }
                if actual != requested && !redirects.iter().any(|(from, _)| from == &requested) {
                    redirects.push((requested, actual));
                }
                pending.push_back(asset.path.clone());
            }
            images.push((path, bytes, assembly));
            if images.len() > self.options.limits.max_assets {
                return Err(Error::ResourceLimit(
                    "deployment assembly count exceeds budget".into(),
                ));
            }
        }
        let mut identities = HashSet::new();
        for (_, _, assembly) in &images {
            if !identities.insert(assembly.identity()?) {
                return Err(Error::TypeLoad(
                    "duplicate deployment identity from different files".into(),
                ));
            }
        }
        for (from, to) in &redirects {
            runtime.add_assembly_redirect(from.clone(), to.clone())?;
        }
        let mut assemblies = Vec::new();
        let mut entry = None;
        for (path, bytes, _) in images {
            let id = runtime.load_assembly_with_origin(&bytes, &path)?;
            if path == self.entry {
                entry = Some(id);
            }
            assemblies.push((id, path));
        }
        for asset in self
            .assets
            .iter()
            .filter(|asset| asset.kind == AssetKind::Native)
        {
            runtime.register_native_library_path(&asset.path)?;
        }
        for (name, value) in &self.configuration.properties {
            let text = match value {
                Json::String(s) => s.clone(),
                _ => value.to_json(),
            };
            let object = runtime.string(&text)?;
            runtime.set_app_context_property(name, Value::Object(object))?;
            if let Json::Bool(enabled) = value {
                runtime.set_app_context_switch(name, *enabled)?;
            }
        }
        let entry = entry.ok_or_else(|| Error::Host("deployment lost entry assembly".into()))?;
        runtime.configure_managed_application(entry)?;
        Ok(LoadedDeployment {
            entry,
            assemblies,
            redirects,
        })
    }
    pub fn to_json(&self) -> String {
        use json::quote;
        let frameworks = self
            .frameworks
            .iter()
            .map(|f| {
                format!(
                    "{{\"name\":{},\"version\":{},\"directory\":{}}}",
                    quote(&f.name),
                    quote(&f.version.to_string()),
                    quote(&f.directory.to_string_lossy())
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let assets=self.assets.iter().map(|a|format!("{{\"package\":{},\"kind\":{},\"relative_path\":{},\"path\":{},\"rid\":{},\"locale\":{},\"framework\":{},\"assembly_version\":{}}}",quote(&a.package),quote(a.kind.as_str()),quote(&a.relative_path),quote(&a.path.to_string_lossy()),a.rid.as_deref().map(quote).unwrap_or_else(||"null".into()),a.locale.as_deref().map(quote).unwrap_or_else(||"null".into()),a.framework.as_deref().map(quote).unwrap_or_else(||"null".into()),a.assembly_version.map(|v|quote(&format!("{}.{}.{}.{}",v[0],v[1],v[2],v[3]))).unwrap_or_else(||"null".into()))).collect::<Vec<_>>().join(",");
        format!("{{\"schema_version\":1,\"entry\":{},\"rid\":{},\"rid_fallbacks\":[{}],\"frameworks\":[{}],\"assets\":[{}],\"decisions\":[{}],\"native_images\":{},\"executes_framework_native_runtime\":false}}",quote(&self.entry.to_string_lossy()),quote(&self.rid),self.rid_fallbacks.iter().map(|r|quote(r)).collect::<Vec<_>>().join(","),frameworks,assets,self.decisions.iter().map(|s|quote(s)).collect::<Vec<_>>().join(","),quote(&format!("{:?}",self.options.native_images)))
    }
}
