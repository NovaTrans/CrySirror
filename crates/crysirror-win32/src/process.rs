// SPDX-License-Identifier: MPL-2.0
//! Identity of the single guest process: pseudo handles, the main thread,
//! version and startup records, loaded modules and the global atom table.
//! Built-in DLLs are export tables whose addresses trap to host
//! implementations; DLLs shipped with a game are mapped images (see
//! `loader`) whose code runs on the guest CPU of the embedding runtime.
use crate::{dll, loader};
use std::collections::BTreeMap;

pub const CURRENT_PROCESS: u32 = 0xffff_ffff;
pub const CURRENT_THREAD: u32 = 0xffff_fffe;
pub const PROCESS_ID: u32 = 0x0000_1000;
pub const THREAD_ID: u32 = 0x0000_1004;
pub const IMAGE_BASE: u32 = 0x0040_0000;
pub const STILL_ACTIVE: u32 = 259;
/// Windows 10 reports 6.2.9200 to an executable without a compatibility
/// manifest, which is what RGSS Game.exe images carry.
pub const VERSION: (u32, u32, u32) = (6, 2, 9200);
const MODULE_BASE: u32 = 0x1000_0000;
const MODULE_STRIDE: u32 = 0x0010_0000;
/// Last module slot: trap addresses of unresolved imports.
const UNRESOLVED_BASE: u32 = MODULE_BASE + 0x3f * MODULE_STRIDE;
type Result<T> = std::result::Result<T, u32>;

pub fn get_version() -> u32 {
    let (major, minor, build) = VERSION;
    build << 16 | minor << 8 | major
}

/// OSVERSIONINFOA (148 bytes) or OSVERSIONINFOEXA (156 bytes), selected by
/// the caller's dwOSVersionInfoSize.
pub fn version_info_a(size: u32) -> Result<Vec<u8>> {
    if size != 148 && size != 156 {
        return Err(122);
    }
    let (major, minor, build) = VERSION;
    let mut out = vec![0; size as usize];
    for (i, v) in [size, major, minor, build, 2].into_iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    if size == 156 {
        // wServicePackMajor/Minor 0, wSuiteMask VER_SUITE_SINGLEUSERTS,
        // wProductType VER_NT_WORKSTATION.
        out[152..154].copy_from_slice(&0x100u16.to_le_bytes());
        out[154] = 1;
    }
    Ok(out)
}

/// x86 processor features of the guest profile, matching the guest CPU's
/// CPUID (crysirror-x86: MMX, SSE, SSE2, CMPXCHG8B, RDTSC; no SSE3 or
/// XSAVE): PF_COMPARE_EXCHANGE_DOUBLE, PF_MMX_INSTRUCTIONS_AVAILABLE,
/// PF_XMMI_INSTRUCTIONS_AVAILABLE, PF_RDTSC_INSTRUCTION_AVAILABLE,
/// PF_PAE_ENABLED, PF_XMMI64_INSTRUCTIONS_AVAILABLE, PF_NX_ENABLED and
/// PF_FASTFAIL_AVAILABLE.
pub fn processor_feature(feature: u32) -> bool {
    matches!(feature, 2 | 3 | 6 | 8 | 9 | 10 | 12 | 23)
}

/// EncodePointer/DecodePointer with a per-process cookie.
#[derive(Clone, Copy)]
pub struct PointerCookie(u32);
impl Default for PointerCookie {
    fn default() -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0x5eed_1234, |d| d.subsec_nanos() ^ d.as_secs() as u32);
        Self(seed | 1)
    }
}
impl PointerCookie {
    pub fn encode(self, p: u32) -> u32 {
        (p ^ self.0).rotate_right(self.0 & 31)
    }
    pub fn decode(self, p: u32) -> u32 {
        p.rotate_left(self.0 & 31) ^ self.0
    }
}

struct Module {
    file: &'static str,
    refs: u32,
}

/// Process state that is not owned by another service table.
pub struct Process {
    pub cookie: PointerCookie,
    pub error_mode: u32,
    pub priority_class: u32,
    pub thread_priority: i32,
    pub exception_filter: u32,
    pub std_handles: [u32; 3],
    pub thread_description: Vec<u16>,
    vectored: Vec<(u32, u32)>,
    next_vectored: u32,
    modules: BTreeMap<u32, Module>,
    native: BTreeMap<u32, NativeModule>,
    unresolved: Vec<(String, String)>,
    atoms: BTreeMap<u16, (Vec<u16>, u32)>,
    pub ctrl_handlers: Vec<u32>,
}

/// A mapped game DLL. The handle is its base address.
#[derive(Clone, Debug)]
pub struct NativeModule {
    /// Guest path ("C:\\Plugins\\x.dll").
    pub path: String,
    pub size: u32,
    pub refs: u32,
    /// Entry point VA (0: none).
    pub entry: u32,
    pub exports: loader::Exports,
    /// DLL_THREAD_ATTACH/DETACH are delivered (DisableThreadLibraryCalls).
    pub thread_calls: bool,
    pub tls: Option<(u32, loader::Tls)>,
    /// DllMain(PROCESS_ATTACH) has returned TRUE.
    pub attached: bool,
    /// Game DLLs this image imports (released with it).
    pub dependencies: Vec<u32>,
    /// Load sequence number (notifications run in load order).
    pub order: u32,
}
impl Default for Process {
    fn default() -> Self {
        Self {
            cookie: PointerCookie::default(),
            error_mode: 0,
            priority_class: 0x20,
            thread_priority: 0,
            exception_filter: 0,
            std_handles: [0; 3],
            thread_description: Vec::new(),
            vectored: Vec::new(),
            next_vectored: 0,
            modules: BTreeMap::new(),
            native: BTreeMap::new(),
            unresolved: Vec::new(),
            atoms: BTreeMap::new(),
            ctrl_handlers: Vec::new(),
        }
    }
}

fn module_key(name: &str) -> String {
    let leaf = name.rsplit(['\\', '/']).next().unwrap_or(name).to_ascii_lowercase();
    if leaf.contains('.') { leaf } else { format!("{leaf}.dll") }
}

impl Process {
    /// The executable is "C:\Game.exe" in the guest namespace.
    pub fn image_path(&self) -> &'static str {
        "C:\\Game.exe"
    }
    pub fn command_line(&self) -> String {
        format!("\"{}\"", self.image_path())
    }

    fn builtin(name: &str) -> Option<(u32, &'static str)> {
        let key = module_key(name);
        dll::builtin_files()
            .enumerate()
            .find(|(_, f)| *f == key)
            .map(|(i, f)| (MODULE_BASE + i as u32 * MODULE_STRIDE, f))
    }

    /// GetModuleHandle: NULL or the executable name select the image; DLLs
    /// are found only once loaded (system DLLs are always mapped).
    pub fn module_handle(&self, name: Option<&str>) -> Result<u32> {
        let Some(name) = name else {
            return Ok(IMAGE_BASE);
        };
        if module_key(name) == "game.exe" {
            return Ok(IMAGE_BASE);
        }
        Self::builtin(name).map(|(h, _)| h).or_else(|| self.native_handle(name)).ok_or(126)
    }

    /// True when `name` is a built-in system DLL (loaded before a game copy).
    pub fn is_builtin(name: &str) -> bool {
        Self::builtin(name).is_some()
    }

    pub fn load_library(&mut self, name: &str) -> Result<u32> {
        if name.is_empty() {
            return Err(87);
        }
        if module_key(name) == "game.exe" {
            return Ok(IMAGE_BASE);
        }
        let (handle, file) = Self::builtin(name).ok_or(126u32)?;
        self.modules.entry(handle).or_insert(Module { file, refs: 0 }).refs += 1;
        Ok(handle)
    }

    pub fn free_library(&mut self, handle: u32) -> Result<()> {
        if handle == IMAGE_BASE {
            return Ok(());
        }
        let mapped = self.file_of(handle).is_some();
        match self.modules.get_mut(&handle) {
            Some(m) => {
                m.refs -= 1;
                if m.refs == 0 {
                    self.modules.remove(&handle);
                }
                Ok(())
            }
            None if mapped => Ok(()),
            None => Err(6),
        }
    }

    fn file_of(&self, handle: u32) -> Option<&'static str> {
        if let Some(m) = self.modules.get(&handle) {
            return Some(m.file);
        }
        let index = handle.checked_sub(MODULE_BASE)? / MODULE_STRIDE;
        (handle % MODULE_STRIDE == 0).then(|| dll::builtin_files().nth(index as usize)).flatten()
    }

    pub fn module_file_name(&self, handle: u32) -> Result<String> {
        if handle == 0 || handle == IMAGE_BASE {
            return Ok(self.image_path().into());
        }
        if let Some(m) = self.native.get(&handle) {
            return Ok(m.path.clone());
        }
        self.file_of(handle)
            .map(|f| format!("C:\\Windows\\System32\\{f}"))
            .ok_or(126)
    }

    /// Guest address of an export. The address identifies the binding; the
    /// guest cannot execute it.
    pub fn proc_address(&self, handle: u32, export: Result<&str>, ordinal: Option<u16>) -> Result<u32> {
        if let Some(m) = self.native.get(&handle) {
            let symbol = match (export, ordinal) {
                (_, Some(n)) => loader::Symbol::Ordinal(n),
                (Ok(name), None) => loader::Symbol::Name(name.into()),
                (Err(e), None) => return Err(e),
            };
            return match m.exports.find(&symbol) {
                Some(loader::Export::Rva(rva)) => Ok(handle + rva),
                Some(loader::Export::Forward(f)) => self.forward(&f),
                None => Err(127),
            };
        }
        let file = self.file_of(handle).ok_or(126u32)?;
        let index = match (export, ordinal) {
            (_, Some(n)) => dll::export_index(file, None, Some(n)),
            (Ok(name), None) => dll::export_index(file, Some(name), None),
            (Err(e), None) => return Err(e),
        }
        .ok_or(127u32)?;
        Ok(handle + 0x1000 + index as u32 * 16)
    }

    /// The (DLL file, export) a guest address of `proc_address` identifies.
    pub fn export_of(&self, address: u32) -> Option<(&'static str, &'static dll::Shim)> {
        let base = address & !(MODULE_STRIDE - 1);
        let file = self.file_of(base).or_else(|| {
            let index = base.checked_sub(MODULE_BASE)? / MODULE_STRIDE;
            dll::builtin_files().nth(index as usize)
        })?;
        let offset = address - base;
        if offset < 0x1000 || offset >= 0x8_0000 || offset % 16 != 0 {
            return None;
        }
        Some((file, dll::export_at(file, ((offset - 0x1000) / 16) as usize)?))
    }
    /// Resolve a forwarder ("DLL.Name" / "DLL.#n") among loaded modules.
    pub fn forward(&self, target: &str) -> Result<u32> {
        let (dll, symbol) = target.rsplit_once('.').ok_or(127u32)?;
        let handle = self.module_handle(Some(dll))?;
        match symbol.strip_prefix('#').map(str::parse::<u16>) {
            Some(Ok(n)) => self.proc_address(handle, Err(127), Some(n)),
            Some(Err(_)) => Err(127),
            None => self.proc_address(handle, Ok(symbol), None),
        }
    }

    fn native_handle(&self, name: &str) -> Option<u32> {
        let key = module_key(name);
        self.native.iter().find(|(_, m)| module_key(&m.path) == key).map(|(h, _)| *h)
    }
    /// A loaded game DLL by file name.
    pub fn find_native(&self, name: &str) -> Option<u32> {
        self.native_handle(name)
    }
    pub fn native(&self, handle: u32) -> Option<&NativeModule> {
        self.native.get(&handle)
    }
    pub fn native_mut(&mut self, handle: u32) -> Option<&mut NativeModule> {
        self.native.get_mut(&handle)
    }
    pub fn add_native(&mut self, base: u32, module: NativeModule) {
        self.native.insert(base, module);
    }
    pub fn remove_native(&mut self, handle: u32) -> Option<NativeModule> {
        self.native.remove(&handle)
    }
    /// Game DLLs in load order (ascending handle is not load order, so the
    /// caller keeps order where it matters).
    pub fn natives(&self) -> impl Iterator<Item = (u32, &NativeModule)> {
        self.native.iter().map(|(h, m)| (*h, m))
    }
    /// The containing game DLL of an address.
    pub fn native_at(&self, address: u32) -> Option<u32> {
        self.native.range(..=address).next_back().filter(|(h, m)| address - **h < m.size).map(|(h, _)| *h)
    }

    /// A trap address for an import no built-in DLL provides: calling it
    /// fails visibly with the DLL and symbol named.
    pub fn unresolved_thunk(&mut self, dll: &str, symbol: &str) -> u32 {
        let key = (module_key(dll), symbol.to_string());
        let index = match self.unresolved.iter().position(|k| *k == key) {
            Some(i) => i,
            None => {
                self.unresolved.push(key);
                self.unresolved.len() - 1
            }
        };
        // 0xff00 slots fill the module stride; later symbols share the last.
        UNRESOLVED_BASE + 0x1000 + (index as u32).min(0xfeff) * 16
    }
    /// The trap range of `unresolved_thunk` (the last module slot).
    pub fn unresolved_range() -> (u32, u32) {
        (UNRESOLVED_BASE, UNRESOLVED_BASE + MODULE_STRIDE)
    }
    pub fn unresolved_import(&self, address: u32) -> Option<(&str, &str)> {
        let offset = address.checked_sub(UNRESOLVED_BASE + 0x1000)?;
        if offset % 16 != 0 {
            return None;
        }
        self.unresolved.get((offset / 16) as usize).map(|(d, s)| (d.as_str(), s.as_str()))
    }

    /// The guest range holding all built-in DLL images.
    pub fn module_range() -> (u32, u32) {
        (MODULE_BASE, MODULE_BASE + 0x40 * MODULE_STRIDE)
    }

    pub fn vectored(&self) -> &[(u32, u32)] {
        &self.vectored
    }
    pub fn remove_vectored(&mut self, handle: u32) -> bool {
        let n = self.vectored.len();
        self.vectored.retain(|(h, _)| *h != handle);
        n != self.vectored.len()
    }

    pub fn add_vectored(&mut self, first: bool, handler: u32) -> u32 {
        self.next_vectored += 1;
        let handle = 0x4c00_0000 + self.next_vectored * 4;
        if first {
            self.vectored.insert(0, (handle, handler));
        } else {
            self.vectored.push((handle, handler));
        }
        handle
    }

    /// GlobalAddAtom: integer atoms ("#123") are returned unchanged; string
    /// atoms are case-insensitive and reference counted.
    pub fn add_atom(&mut self, name: &[u16]) -> Result<u16> {
        let text = String::from_utf16_lossy(name);
        if let Some(n) = text.strip_prefix('#') {
            let n: u32 = n.parse().map_err(|_| 87u32)?;
            return if (1..0xc000).contains(&n) { Ok(n as u16) } else { Err(87) };
        }
        if name.is_empty() || name.len() > 255 {
            return Err(87);
        }
        let folded: Vec<u16> = name.iter().map(|&u| crate::nls::ordinal_upper(u)).collect();
        if let Some((atom, entry)) = self.atoms.iter_mut().find(|(_, (n, _))| *n == folded) {
            entry.1 += 1;
            return Ok(*atom);
        }
        let atom = (0xc000..=0xffff).find(|a| !self.atoms.contains_key(a)).ok_or(8u32)?;
        self.atoms.insert(atom, (folded, 1));
        Ok(atom)
    }
}
