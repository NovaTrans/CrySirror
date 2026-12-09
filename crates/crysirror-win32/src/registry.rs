// SPDX-License-Identifier: MPL-2.0
//! Application-scoped 32-bit registry. Persistent keys are directories and each
//! value has its own atomic record so independent writers never replace a hive.
use crysirror_core::{
    path::{Mount, VfsPath},
    service::ClientStorage,
};
use crysirror_resource::io::read_all;
use std::collections::BTreeMap;

pub const NOT_FOUND: u32 = 2;
pub const DENIED: u32 = 5;
pub const INVALID_HANDLE: u32 = 6;
pub const NO_MEMORY: u32 = 8;
pub const INVALID_DATA: u32 = 13;
pub const UNSUPPORTED: u32 = 50;
pub const INVALID_PARAMETER: u32 = 87;
pub const MORE_DATA: u32 = 234;
pub const MAX_DATA: usize = 8 << 20;
const ALL_ACCESS: u32 = 0xf003f;
const IO_ERROR: u32 = 1016;
const PREFIX: &str = "Win32Registry-v1";

type KeyId = [u8; 32];
const HKCR: u32 = 0x80000000;
const HKCU: u32 = 0x80000001;
const HKLM: u32 = 0x80000002;
const HKU: u32 = 0x80000003;
const HKCC: u32 = 0x80000005;

fn root_id(h: u32) -> KeyId {
    *blake3::hash(&h.to_le_bytes()).as_bytes()
}
fn descend(mut base: KeyId, names: &str) -> KeyId {
    for n in names.split('\\') {
        base = id(&base, &n.encode_utf16().collect::<Vec<_>>())
    }
    base
}

#[derive(Clone, Copy)]
struct Classes {
    user: KeyId,
    machine: KeyId,
    machine_visible: bool,
}
impl Classes {
    fn root() -> Self {
        Self {
            user: descend(descend(root_id(HKU), ".Default"), "Software\\Classes"),
            machine: descend(root_id(HKLM), "Software\\Classes"),
            machine_visible: true,
        }
    }
}
// The documented merged subtrees retain non-duplicate machine children. A
// duplicate leaf outside this list completely hides the underlying machine key.
fn merged_containers() -> &'static std::collections::BTreeSet<KeyId> {
    static CACHE: std::sync::OnceLock<std::collections::BTreeSet<KeyId>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        let mut keys = std::collections::BTreeSet::new();
        let root = Classes::root().user;
        keys.insert(root);
        for branch in [
            "*\\shellex\\ContextMenuHandlers",
            "*\\shellex\\PropertySheetHandlers",
            "AppID",
            "CLSID",
            "Component Categories",
            "Drive\\shellex\\ContextMenuHandlers",
            "Drive\\shellex\\PropertySheetHandlers",
            "FileType",
            "Folder\\shellex\\ColumnHandler",
            "Folder\\shellex\\ContextMenuHandlers",
            "Folder\\shellex\\ExtShellFolderViews",
            "Folder\\shellex\\PropertySheetHandlers",
            "Installer\\Components",
            "Installer\\Features",
            "Installer\\Products",
            "Interface",
            "Mime\\Database\\Charset",
            "Mime\\Database\\Codepage",
            "Mime\\Database\\Content Type",
            "TypeLib",
        ] {
            let mut node = root;
            for name in branch.split('\\') {
                node = descend(node, name);
                keys.insert(node);
            }
        }
        keys
    })
}
fn system_keys() -> &'static std::collections::BTreeSet<KeyId> {
    static CACHE: std::sync::OnceLock<std::collections::BTreeSet<KeyId>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        let mut keys = std::collections::BTreeSet::new();
        for (root, parts) in [
            (HKU, ".Default"),
            (
                HKLM,
                "System\\CurrentControlSet\\Hardware Profiles\\Current",
            ),
            (HKLM, "Software\\Classes"),
        ] {
            let mut node = root_id(root);
            for part in parts.split('\\') {
                node = descend(node, part);
                keys.insert(node);
            }
        }
        keys
    })
}

#[derive(Clone)]
struct Key {
    id: KeyId,
    access: u32,
    classes: Option<Classes>,
    machine_ancestors: Vec<KeyId>,
}
#[derive(Default)]
struct VolatileKey {
    class: Vec<u16>,
    values: BTreeMap<KeyId, Value>,
}
#[derive(Clone)]
pub struct Value {
    pub ty: u32,
    pub data: Vec<u8>,
}

pub struct Registry {
    handles: BTreeMap<u32, Key>,
    next: u32,
    volatile: BTreeMap<KeyId, VolatileKey>,
    volatile_bytes: usize,
}
impl Default for Registry {
    fn default() -> Self {
        Self {
            handles: BTreeMap::new(),
            next: 0x51000000,
            volatile: Default::default(),
            volatile_bytes: 0,
        }
    }
}

// NT registry lookup uses an ordinal, case-insensitive name. Do not expand
// a single unit into multiple characters or discard unpaired surrogates.
fn id(parent: &KeyId, name: &[u16]) -> KeyId {
    let mut h = blake3::Hasher::new();
    h.update(parent);
    for &unit in name {
        let folded = crate::nls::ordinal_upper(unit);
        h.update(&folded.to_le_bytes());
    }
    *h.finalize().as_bytes()
}
fn hex(key: KeyId) -> String {
    blake3::Hash::from_bytes(key).to_hex().to_string()
}
fn path(key: KeyId, leaf: Option<KeyId>) -> VfsPath {
    let mut name = format!("{PREFIX}/{}", hex(key));
    if let Some(leaf) = leaf {
        name.push('/');
        name.push_str(&hex(leaf))
    }
    VfsPath::new(Mount::Save, &name).unwrap()
}

fn directory(s: &dyn ClientStorage, p: &VfsPath) -> Result<bool, u32> {
    match s
        .metadata(Mount::Save, p.relative())
        .map_err(|_| IO_ERROR)?
    {
        Some(m) if !m.is_directory => Err(INVALID_DATA),
        m => Ok(m.is_some()),
    }
}
// create_directory is exclusive. A race loser observes the completed directory.
fn mkdir(s: &dyn ClientStorage, p: &VfsPath) -> Result<bool, u32> {
    if directory(s, p)? {
        return Ok(false);
    }
    match s.create_directory(p) {
        Ok(()) => Ok(true),
        Err(_) if directory(s, p)? => Ok(false),
        Err(_) => Err(IO_ERROR),
    }
}
fn access(request: u32) -> Result<u32, u32> {
    if request & 0x300 == 0x300 {
        return Err(INVALID_PARAMETER);
    }
    let mut mask = request & !0x300; // 32-bit guest OS has a single registry view.
    for (bit, rights) in [
        (0x80000000, 0x20019),
        (0x40000000, 0x20006),
        (0x20000000, 0x20019),
        (0x10000000, ALL_ACCESS),
        (0x02000000, ALL_ACCESS),
    ] {
        if mask & bit != 0 {
            mask = (mask & !bit) | rights
        }
    }
    if mask & !ALL_ACCESS != 0 {
        return Err(DENIED);
    }
    Ok(mask)
}

impl Registry {
    fn key(&self, h: u32) -> Result<Key, u32> {
        let root = match h {
            HKCR => Classes::root().machine,
            HKCU => descend(root_id(HKU), ".Default"),
            HKLM | HKU => root_id(h),
            HKCC => descend(
                root_id(HKLM),
                "System\\CurrentControlSet\\Hardware Profiles\\Current",
            ),
            0x80000004 | 0x80000006 | 0x80000050 | 0x80000060 => return Err(UNSUPPORTED),
            _ => return self.handles.get(&h).cloned().ok_or(INVALID_HANDLE),
        };
        Ok(Key {
            id: root,
            access: ALL_ACCESS,
            classes: (h == HKCR).then(Classes::root),
            machine_ancestors: Vec::new(),
        })
    }

    fn exists(&self, s: &dyn ClientStorage, key: KeyId) -> Result<bool, u32> {
        Ok(system_keys().contains(&key)
            || self.volatile.contains_key(&key)
            || directory(s, &path(key, None))?)
    }
    pub fn close(&mut self, h: u32) -> Result<(), u32> {
        if matches!(h, 0x80000000..=0x80000006 | 0x80000050 | 0x80000060) {
            return Ok(());
        }
        self.handles.remove(&h).map(|_| ()).ok_or(INVALID_HANDLE)
    }

    /// None opens an existing key; Some supplies (volatile, optional class)
    /// for creation. Returns a handle and REG_CREATED_NEW_KEY/REG_OPENED_EXISTING_KEY.
    pub fn open(
        &mut self,
        s: &dyn ClientStorage,
        h: u32,
        sub: &[u16],
        rights: u32,
        create: Option<(bool, &[u16])>,
    ) -> Result<(u32, u32), u32> {
        let parent = self.key(h)?;
        let rights = access(rights)?;
        if sub.is_empty() && h >= 0x80000000 {
            return Ok((h, 2));
        }
        if self.handles.len() >= 16384 {
            return Err(NO_MEMORY);
        }
        let handle = self
            .next
            .checked_add(1)
            .filter(|h| *h < 0x80000000)
            .ok_or(NO_MEMORY)?;
        let mut current = parent.id;
        let mut classes = parent.classes;
        let mut machine_ancestors = parent.machine_ancestors;
        let mut created = false;
        if sub.len() > 32767 || sub.first() == Some(&92) {
            return Err(INVALID_PARAMETER);
        }
        let mut parts = sub.split(|c| *c == 92).filter(|p| !p.is_empty()).peekable();
        if parts.clone().any(|p| p.len() > 255) {
            return Err(206);
        }
        if parts.clone().count() + machine_ancestors.len() > 512 {
            return Err(206);
        }
        while let Some(part) = parts.next() {
            let mut child = id(&current, part);
            if let Some(view) = classes {
                let user = id(&view.user, part);
                let machine = id(&view.machine, part);
                let user_exists = self.exists(s, user)?;
                let visible =
                    view.machine_visible && (!user_exists || merged_containers().contains(&user));
                child = if user_exists { user } else { machine };
                if !user_exists && !visible && create.is_none() {
                    return Err(NOT_FOUND);
                }
                classes = Some(Classes {
                    user,
                    machine,
                    machine_visible: visible,
                });
            }
            let p = path(child, None);
            let parent_volatile = self.volatile.contains_key(&current);
            created = false;
            if !self.exists(s, child)? {
                let Some((volatile, class)) = create else {
                    return Err(NOT_FOUND);
                };
                if parent_volatile && !volatile {
                    return Err(1021);
                }
                let class = if parts.peek().is_none() { class } else { &[] };
                if volatile {
                    if self.volatile.len() >= 16384 || class.len() > 255 {
                        return Err(NO_MEMORY);
                    }
                    self.volatile.insert(
                        child,
                        VolatileKey {
                            class: class.to_vec(),
                            values: Default::default(),
                        },
                    );
                    created = true;
                } else {
                    mkdir(s, &VfsPath::new(Mount::Save, PREFIX).unwrap())?;
                    if classes.is_some() {
                        for &ancestor in &machine_ancestors {
                            if !self.exists(s, ancestor)? {
                                mkdir(s, &path(ancestor, None))?;
                            }
                        }
                    }
                    created = mkdir(s, &p)?;
                    if created && !class.is_empty() {
                        let meta =
                            VfsPath::new(Mount::Save, &format!("{}/class", p.relative())).unwrap();
                        let bytes: Vec<_> = class.iter().flat_map(|w| w.to_le_bytes()).collect();
                        if s.write_atomic(&meta, &bytes).is_err() {
                            let _ = s.remove_directory(&p);
                            return Err(IO_ERROR);
                        }
                    }
                }
            }
            if let Some(v) = classes {
                machine_ancestors.push(v.machine);
            }
            current = child;
        }
        self.next = handle;
        self.handles.insert(
            handle,
            Key {
                id: current,
                access: rights,
                classes,
                machine_ancestors,
            },
        );
        Ok((handle, if created { 1 } else { 2 }))
    }

    /// Class supplied on first creation. Opening an existing key preserves it.
    pub fn class(&self, s: &dyn ClientStorage, h: u32) -> Result<Vec<u16>, u32> {
        let key = self.key(h)?;
        if key.access & 1 == 0 {
            return Err(DENIED);
        }
        if let Some(v) = self.volatile.get(&key.id) {
            return Ok(v.class.clone());
        }
        let p = VfsPath::new(
            Mount::Save,
            &format!("{}/class", path(key.id, None).relative()),
        )
        .unwrap();
        if s.metadata(Mount::Save, p.relative())
            .map_err(|_| IO_ERROR)?
            .is_none()
        {
            return Ok(Vec::new());
        }
        let reader = s.open_read(&p).map_err(|_| IO_ERROR)?;
        let bytes = read_all(reader.as_ref(), 65534).map_err(|_| IO_ERROR)?;
        if bytes.len() % 2 != 0 {
            return Err(INVALID_DATA);
        }
        Ok(bytes
            .chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .collect())
    }

    pub fn set(
        &mut self,
        s: &dyn ClientStorage,
        h: u32,
        name: &[u16],
        value: Value,
    ) -> Result<(), u32> {
        let key = self.key(h)?;
        if key.access & 2 == 0 {
            return Err(DENIED);
        }
        if name.len() > 16383 {
            return Err(INVALID_PARAMETER);
        }
        if value.data.len() > MAX_DATA {
            return Err(NO_MEMORY);
        }
        let target = match key.classes {
            Some(v) if self.exists(s, v.user)? => v.user,
            Some(v) => v.machine,
            None => key.id,
        };
        let entry = id(&target, name);
        if let Some(volatile) = self.volatile.get_mut(&target) {
            let existing = volatile.values.get(&entry).map_or(0, |v| v.data.len() + 64);
            let bytes = self.volatile_bytes - existing + value.data.len() + 64;
            if bytes > 32 << 20 {
                return Err(NO_MEMORY);
            }
            volatile.values.insert(entry, value);
            self.volatile_bytes = bytes;
        } else {
            let mut record = Vec::with_capacity(value.data.len() + 4);
            record.extend(value.ty.to_le_bytes());
            record.extend(value.data);
            s.write_atomic(&path(target, Some(entry)), &record)
                .map_err(|_| IO_ERROR)?;
        }
        Ok(())
    }
    pub(crate) fn delete_value(&mut self, s: &dyn ClientStorage, h:u32, name:&[u16])->Result<(),u32>{
        let key=self.key(h)?;
        if key.access & 2 == 0 { return Err(DENIED); }
        // Profile mappings open only ordinary HKCU and HKLM keys.
        if key.classes.is_some(){return Err(UNSUPPORTED);}
        let entry=id(&key.id,name);
        if let Some(k)=self.volatile.get_mut(&key.id) {
            let old=k.values.remove(&entry).ok_or(NOT_FOUND)?;
            self.volatile_bytes-=old.data.len()+64;
        } else {
            let p=path(key.id,Some(entry));
            if s.metadata(Mount::Save,p.relative()).map_err(|_|IO_ERROR)?.is_none(){return Err(NOT_FOUND);}
            s.remove(&p).map_err(|_|IO_ERROR)?;
        }
        Ok(())
    }
    pub fn query(&self, s: &dyn ClientStorage, h: u32, name: &[u16]) -> Result<Value, u32> {
        let key = self.key(h)?;
        if key.access & 1 == 0 {
            return Err(DENIED);
        }
        if name.len() > 16383 {
            return Err(INVALID_PARAMETER);
        }
        if let Some(v) = key.classes {
            if self.exists(s, v.user)? {
                match self.read_value(s, v.user, name) {
                    Err(NOT_FOUND) if v.machine_visible => {}
                    r => return r,
                }
            }
            return self.read_value(s, v.machine, name);
        }
        self.read_value(s, key.id, name)
    }

    fn read_value(&self, s: &dyn ClientStorage, target: KeyId, name: &[u16]) -> Result<Value, u32> {
        let entry = id(&target, name);
        if let Some(volatile) = self.volatile.get(&target) {
            return volatile.values.get(&entry).cloned().ok_or(NOT_FOUND);
        }
        let p = path(target, Some(entry));
        if s.metadata(Mount::Save, p.relative())
            .map_err(|_| IO_ERROR)?
            .is_none()
        {
            return Err(NOT_FOUND);
        }
        let reader = s.open_read(&p).map_err(|_| IO_ERROR)?;
        let data = read_all(reader.as_ref(), (4 + MAX_DATA) as u64).map_err(|_| IO_ERROR)?;
        let (ty, data) = data.split_at_checked(4).ok_or(INVALID_DATA)?;
        Ok(Value {
            ty: u32::from_le_bytes(ty.try_into().unwrap()),
            data: data.to_vec(),
        })
    }
}
