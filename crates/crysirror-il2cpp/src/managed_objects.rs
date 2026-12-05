// SPDX-License-Identifier: MPL-2.0
//! Allocations of ordinary v27 managed classes. The original TypeDef and field
//! layout live in the IL2CPP domain. A private CLR Object[] holds the traced
//! reference slots and an RAII GC root retains it. It is never exposed as the
//! allocated object's CLR type. No on-disk or host pointer is a guest reference.
use crate::{
    UsageIdentity,
    class_layout::FieldStorage,
    clr::{self, MethodHandle, Runtime, TypeHandle, Value, heap::RootedObject, value::ObjectData},
    native_image::ImageRuntime,
    types::RegisteredTypes,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{HashMap, HashSet},
    hash::BuildHasher,
    sync::{Arc, LazyLock, Mutex},
};

mod array_pool;
mod closed_reference;
mod delegate;
mod hash_set;
mod inline_values;
mod lazy;
mod literals;
mod list;
mod regex;
pub(crate) mod reflection;
mod stack;
mod type_key_table;
pub(crate) use closed_reference::empty_constructor;

const MAX_OBJECTS: usize = 16_384;
const MAX_TOTAL: usize = 32 << 20;
const MAX_INSTANCE: usize = 1 << 20;
const MAX_FIELDS: usize = 4096;
const MAX_FACTORIES: usize = 1024;
const MAX_LAYOUT_BYTES: usize = 4 << 20;
const HEADER: u32 = 16;

#[derive(Clone)]
struct Slot {
    owner: u32,
    token: u32,
    offset: u32,
    width: u32,
    reference: Option<usize>,
}
struct Shape {
    owner: u32,
    assignable: HashSet<UsageIdentity>,
    payload: usize,
    charge: usize,
    references: usize,
    fields: Vec<Slot>,
}

impl Shape {
    fn read(types: &RegisteredTypes, owner: u32) -> Result<Self> {
        let parent = types.metadata.parent_type(owner)?;
        let (_, multicast) = types.metadata.by_value_type_index("mscorlib", "System", "MulticastDelegate")?;
        let concrete_delegate = parent == multicast && types.metadata.object_flags(owner)?.0 & 0x180 == 0x100;
        Self::read_layout(types, owner, concrete_delegate)
    }

    fn read_layout(types: &RegisteredTypes, owner: u32, inherited: bool) -> Result<Self> {
        let (object, object_index) =
            types
                .metadata
                .by_value_type_index("mscorlib.dll", "System", "Object")?;
        let mut seen = HashSet::new();
        let mut class = owner;
        let mut fields = Vec::new();
        let mut inline_values = inline_values::InlineValues::default();
        let mut references = 0;
        let mut total = 0;
        loop {
            ensure!(
                seen.len() < 128 && seen.insert(class),
                "unsupported or cyclic IL2CPP object ancestry"
            );
            let (flags, features) = types.metadata.object_flags(class)?;
            ensure!(
                flags & (0x20 | 0x1000 | 0x10) == 0 && features & (1 | 2 | 4 | 32) == 0,
                "object needs interface, explicit, value-type, finalizer, or interop semantics"
            );
            if class == owner && !inherited {
                ensure!(flags & 0x80 == 0, "cannot allocate abstract IL2CPP class")
            }
            let layout = types.class_layout(class)?;
            if class == owner {
                total = layout.instance_size
            }
            ensure!(
                layout.instance_size >= HEADER
                    && layout.instance_size <= total
                    && total as usize <= MAX_INSTANCE,
                "unsupported managed object size"
            );
            ensure!(
                !(layout.image == "mscorlib.dll"
                    && layout.namespace == "System"
                    && matches!(
                        layout.name,
                        "String" | "Array" | "Exception" | "MarshalByRefObject"
                    ))
                    && (inherited
                        || !(layout.image == "mscorlib.dll"
                            && layout.namespace == "System"
                            && matches!(layout.name, "Delegate" | "MulticastDelegate")))
                    && !(layout.image == "UnityEngine.CoreModule.dll"
                        && layout.namespace == "UnityEngine"
                        && layout.name == "Object"),
                "object requires its specialized runtime allocator"
            );
            for field in layout.fields {
                let FieldStorage::Instance { offset } = field.storage else {
                    continue;
                };
                let inline_generic = field.type_tag == 0x15 && field.width.is_none();
                let width = if inline_generic {
                    inline_values::nullable_width(types, &field)
                        .with_context(|| format!("inline generic {}.{}", layout.name, field.name))?
                } else {
                    field.width.with_context(|| {
                        format!(
                            "indeterminate IL2CPP instance field width for {}.{}",
                            layout.name, field.name
                        )
                    })?
                };
                ensure!(
                    field.type_modifiers == 0
                        && offset >= HEADER
                        && offset.checked_add(width).is_some_and(|end| end <= total)
                        && fields.len() < MAX_FIELDS,
                    "invalid or excessive IL2CPP instance field {}.{}",
                    layout.name,
                    field.name
                );
                let reference = match field.type_tag {
                    2..=0x0d | 0x18 | 0x19 => None,
                    0x11 => {
                        inline_values.check(types, &field).with_context(|| {
                            format!("inline instance field {}.{}", layout.name, field.name)
                        })?;
                        None
                    }
                    0x15 if inline_generic => None,
                    0x0e | 0x12 | 0x15 | 0x1c | 0x1d => {
                        ensure!(
                            width == 8 && offset.is_multiple_of(8),
                            "misaligned managed reference field"
                        );
                        if matches!(field.type_tag, 0x12 | 0x15 | 0x1d) {
                            types.class_identity(field.type_index)?;
                        }
                        let index = references;
                        references += 1;
                        Some(index)
                    }
                    tag => bail!(
                        "unsupported managed instance field {}.{} (tag {tag:#x})",
                        layout.name,
                        field.name
                    ),
                };
                fields.try_reserve(1)?;
                fields.push(Slot {
                    owner: class,
                    token: field.token,
                    offset,
                    width,
                    reference,
                });
            }
            let parent = types.metadata.parent_type(class)?;
            if class == object {
                ensure!(parent == u32::MAX, "invalid System.Object parent");
                break;
            }
            class = if parent == object_index {
                object
            } else {
                types.class_definition(parent)?
            };
        }
        fields.sort_unstable_by_key(|f| f.offset);
        ensure!(
            fields
                .windows(2)
                .all(|p| p[0].offset + p[0].width <= p[1].offset),
            "overlapping instance fields require explicit layout support"
        );
        let payload = (total - HEADER) as usize;
        let charge = total as usize
            + references * std::mem::size_of::<Value>()
            + std::mem::size_of::<Instance>();
        Ok(Self {
            owner,
            assignable: nominal_types(types, types.metadata.definition_byval(owner)?)?,
            payload,
            charge,
            references,
            fields,
        })
    }
}

struct Instance {
    regex: Option<regex::CompiledRegex>,
    set: Option<RootedObject>,
    shape: Arc<Shape>,
    bytes: Vec<u8>,
    root: RootedObject,
    _ticket: Ticket,
}

// Numeric transport is limited to I4. Keep active identities disjoint across
// runtimes and from the positive UnityEngine.Object IDs. Only the domain's
// table can authenticate a ticket. No production API casts an I4 to ObjectRef.
static LIVE: LazyLock<Mutex<HashSet<i32>>> = LazyLock::new(Default::default);
struct Ticket(i32);
impl Ticket {
    fn issue(object: clr::ObjectRef) -> clr::Result<Self> {
        let mut live = LIVE
            .lock()
            .map_err(|_| clr::Error::Host("guest identity lock poisoned".into()))?;
        live.try_reserve(1).map_err(limit)?;
        for salt in 0..32u8 {
            let candidate = (live.hasher().hash_one((object, salt)) as u32 | 0x8000_0000) as i32;
            if live.insert(candidate) {
                return Ok(Self(candidate));
            }
        }
        Err(clr::Error::ResourceLimit(
            "managed object identity space exhausted".into(),
        ))
    }
}
impl Drop for Ticket {
    fn drop(&mut self) {
        LIVE.lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

#[derive(Default)]
struct Store {
    registration: Option<Arc<()>>,
    heap_id: Option<u64>,
    instances: HashMap<i32, Instance>,
    vectors: HashMap<i32, Vector>,
    literals: HashMap<i32, literals::Literal>,
    pools: HashMap<i32, array_pool::Pool>,
    reflection_types:HashMap<u32,i32>,
    literal_indices: HashMap<u32, i32>,
    empty_vectors: HashMap<u32, i32>,
    tickets: HashMap<clr::ObjectRef, i32>,
    statics: HashMap<(u32, u32, Option<u32>), RootedObject>,
    pending: usize,
    bytes: usize,
}

fn limit(error: impl std::fmt::Display) -> clr::Error {
    clr::Error::ResourceLimit(error.to_string())
}
fn lock(st: &Mutex<Store>) -> clr::Result<std::sync::MutexGuard<'_, Store>> {
    st.lock()
        .map_err(|_| clr::Error::Host("managed object store poisoned".into()))
}

struct Reservation<'a> {
    store: &'a Mutex<Store>,
    charge: usize,
    published: bool,
}
impl<'a> Reservation<'a> {
    fn new(store: &'a Mutex<Store>, shape: &Shape, heap: u64) -> clr::Result<Self> {
        let mut st = lock(store)?;
        if st.heap_id != Some(heap) {
            return Err(clr::Error::Host("foreign IL2CPP allocation domain".into()));
        }
        if st.tickets.len() + st.pending >= MAX_OBJECTS || st.bytes + shape.charge > MAX_TOTAL {
            return Err(clr::Error::ResourceLimit(
                "IL2CPP managed object budget exhausted".into(),
            ));
        }
        st.bytes += shape.charge;
        st.pending += 1;
        Ok(Self {
            store,
            charge: shape.charge,
            published: false,
        })
    }
    fn publish(
        mut self,
        shape: Arc<Shape>,
        bytes: Vec<u8>,
        root: RootedObject,
    ) -> clr::Result<i32> {
        let mut st = lock(self.store)?;
        st.instances.try_reserve(1).map_err(limit)?;
        st.tickets.try_reserve(1).map_err(limit)?;
        let ticket = Ticket::issue(root.object())?;
        let id = ticket.0;
        st.tickets.insert(root.object(), id);
        st.instances.insert(
            id,
            Instance {
                regex: None,
                set: None,
                shape,
                bytes,
                root,
                _ticket: ticket,
            },
        );
        st.pending -= 1;
        self.published = true;
        Ok(id)
    }
}
impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if !self.published {
            let mut st = self.store.lock().unwrap_or_else(|e| e.into_inner());
            st.pending -= 1;
            st.bytes -= self.charge;
        }
    }
}

fn allocate(
    runtime: &mut Runtime,
    store: &Mutex<Store>,
    shape: &Arc<Shape>,
    guard: Option<&MethodHandle>,
) -> clr::Result<i32> {
    let reservation = Reservation::new(store, shape, runtime.heap.id())?;
    let element_type = TypeHandle::builtin(0x1c); // private System.Object[] storage
    runtime.heap.check_array_allocation_for_type(
        &element_type,
        shape.references,
        1,
        &Value::Null,
    )?;
    let mut elements = Vec::new();
    elements
        .try_reserve_exact(shape.references)
        .map_err(limit)?;
    elements.resize(shape.references, Value::Null);
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(shape.payload).map_err(limit)?;
    bytes.resize(shape.payload, 0);
    let object = runtime.heap.allocate(ObjectData::Array {
        element_type,
        lengths: vec![shape.references],
        lower_bounds: vec![0],
        elements: elements.into(),
    })?;
    let root = runtime.root(object)?;
    // object_new allocates before running ClassInit. Reentrancy must not hold
    // the object-table lock; on exception the local root and budget are released.
    if let Some(guard) = guard
        && runtime
            .invoke_preserving_exception(guard.clone(), &[])?
            .is_some()
    {
        return Err(clr::Error::InvalidProgram(
            "non-void IL2CPP allocation class initializer".into(),
        ));
    }
    reservation.publish(shape.clone(), bytes, root)
}

#[derive(Default)]
pub(crate) struct ManagedObjects {
    store: Arc<Mutex<Store>>,
    factories: HashMap<UsageIdentity, (Option<MethodHandle>, MethodHandle)>,
    layout_bytes: usize,
    scalar_fields: HashMap<(u32, u32, u8, bool), MethodHandle>,
    set_methods: HashMap<(u64, u32, u32, bool), MethodHandle>,
    list_initializers: HashMap<UsageIdentity, MethodHandle>,
    lazy_initializers: HashMap<UsageIdentity, MethodHandle>,
    regex_methods: HashMap<(u32, bool), MethodHandle>,
    literal_methods: HashMap<(u32, bool), MethodHandle>,
    vector_methods: HashMap<(u32, VectorOp), MethodHandle>,
    field_methods: HashMap<(u32, u32, bool, bool), MethodHandle>,
}
impl ManagedObjects {
    pub(crate) fn virtual_call(&self, vm:&mut ImageRuntime, owner:u32, compatible:HashSet<u32>, method:MethodHandle) -> Result<MethodHandle> {
        let store=self.store.clone();
        Ok(vm.shared_runtime().lock()?.define_scalar_callback(1,true,Arc::new(move |rt,args|{
            let id=args[0].as_i32()?;
            if id==0 {return Err(clr::Error::Managed{type_name:"System.NullReferenceException".into(),message:"null virtual method receiver".into(),stack_trace:Vec::new()})}
            {
                let st=lock(&store)?;
                let object=st.instances.get(&id).filter(|o| st.heap_id==Some(rt.heap.id()) && o.shape.assignable.contains(&UsageIdentity::Class{type_def:owner})).ok_or_else(||clr::Error::Host("invalid virtual method receiver".into()))?;
                if !compatible.contains(&object.shape.owner) {return Err(clr::Error::Unsupported("overridden IL2CPP virtual target".into()))}
            }
            rt.invoke_preserving_exception(method.clone(),args)
        }))?)
    }
    pub(crate) fn scalar_field(
        &mut self,
        vm: &mut ImageRuntime,
        types: &RegisteredTypes,
        owner: u32,
        offset: u32,
        width: u8,
        write:bool,
    ) -> Result<MethodHandle> {
        let key = (owner,offset,width,write);
        if let Some(m) = self.scalar_fields.get(&key) {
            return Ok(m.clone());
        }
        let layout = types.class_layout(owner)?;
        let field = layout
            .fields
            .iter()
            .find(|f| f.storage == (FieldStorage::Instance { offset }))
            .context("missing scalar instance field")?;
        let packed_nullable=field.type_tag==0x15 && field.width.is_none() && inline_values::nullable_width(types,field)?==u32::from(width);
        let inline_bits=field.type_tag==0x11 && field.width==Some(u32::from(width)) && inline_values::InlineValues::default().check(types,field).is_ok();
        ensure!(
            (inline_bits || packed_nullable || (field.width==Some(u32::from(width)) && matches!((width,field.type_tag),(1,2|4|5)|(2,3|6|7)|(4,8|9))))
                && matches!(width,1|2|4)
                && field.type_modifiers==0
                && offset >= HEADER
                && offset
                    .checked_add(u32::from(width))
                    .is_some_and(|end| end <= layout.instance_size),
            "invalid scalar instance destination"
        );
        let store = self.store.clone();
        let m = vm.shared_runtime().lock()?.define_scalar_callback(
            1+usize::from(write),
            !write,
            Arc::new(move |rt, args| {
                let id = args[0].as_i32()?;
                if id == 0 {
                    return Err(clr::Error::Managed {
                        type_name: "System.NullReferenceException".into(),
                        message: "null field receiver".into(),
                        stack_trace: vec![],
                    });
                }
                let mut st = lock(&store)?;
                if st.heap_id != Some(rt.heap.id()) {
                    return Err(clr::Error::Host("foreign field runtime".into()));
                }
                let o = st
                    .instances
                    .get_mut(&id)
                    .filter(|o| {
                        o.shape
                            .assignable
                            .contains(&UsageIdentity::Class { type_def: owner })
                    })
                    .ok_or_else(|| clr::Error::Host("invalid field receiver".into()))?;
                let start = (offset - HEADER) as usize;
                if !write {
                    let mut data=[0u8;4];
                    data[..width as usize].copy_from_slice(&o.bytes[start..start+width as usize]);
                    return Ok(Some(Value::I32(i32::from_le_bytes(data))))
                }
                o.bytes[start..start + width as usize]
                    .copy_from_slice(&args[1].as_i32()?.to_le_bytes()[..width as usize]);
                Ok(None)
            }),
        )?;
        self.scalar_fields.insert(key, m.clone());
        Ok(m)
    }
    pub(crate) fn allocator(
        &mut self,
        vm: &mut ImageRuntime,
        types: &RegisteredTypes,
        owner: u32,
        ensure_initialized: MethodHandle,
    ) -> Result<MethodHandle> {
        self.allocator_for(
            vm,
            types,
            UsageIdentity::Class { type_def: owner },
            Some(ensure_initialized),
        )
    }
    pub(crate) fn allocator_for(
        &mut self,
        vm: &mut ImageRuntime,
        types: &RegisteredTypes,
        identity: UsageIdentity,
        ensure_initialized: Option<MethodHandle>,
    ) -> Result<MethodHandle> {
        let shared = vm.shared_runtime();
        let mut runtime = shared.lock()?;
        {
            let st = lock(&self.store)?;
            ensure!(
                st.registration
                    .as_ref()
                    .is_none_or(|id| Arc::ptr_eq(id, &types.registration_id))
                    && st.heap_id.is_none_or(|id| id == runtime.heap.id()),
                "foreign IL2CPP object domain"
            );
        }
        if let Some((guard, method)) = self.factories.get(&identity) {
            ensure!(
                *guard == ensure_initialized,
                "conflicting object initializer"
            );
            return Ok(method.clone());
        }
        ensure!(
            self.factories.len() < MAX_FACTORIES,
            "IL2CPP object factory budget exhausted"
        );
        self.factories.try_reserve(1)?;
        let shape = Arc::new(match (&identity, &ensure_initialized) {
            (UsageIdentity::Class { type_def }, Some(_)) => Shape::read(types, *type_def)?,
            (
                UsageIdentity::GenericClass {
                    type_def,
                    arguments,
                },
                guard,
            ) => closed_reference::instance_shape(types, *type_def, arguments, guard.is_some())?,
            _ => bail!("unsupported allocation type or missing class guard"),
        });
        let layout_bytes = self.layout_bytes
            + shape.fields.capacity() * std::mem::size_of::<Slot>()
            + std::mem::size_of::<Shape>();
        ensure!(
            layout_bytes <= MAX_LAYOUT_BYTES,
            "IL2CPP object layout budget exhausted"
        );
        let store = self.store.clone();
        let guard = ensure_initialized.clone();
        let method = runtime.define_scalar_factory(move |runtime| {
            allocate(runtime, &store, &shape, guard.as_ref())
        })?;
        let mut st = lock(&self.store)?;
        st.registration = Some(types.registration_id.clone());
        st.heap_id = Some(runtime.heap.id());
        self.factories
            .insert(identity, (ensure_initialized, method.clone()));
        self.layout_bytes = layout_bytes;
        Ok(method)
    }
}

// The CLR array is private backing storage. Exact IL2CPP element identity is
// kept alongside the root; CLR corlib TypeHandles from a different metadata
// universe are never synthesized for game classes.
struct Vector {
    element: Option<u32>,
    root: RootedObject,
    _ticket: Ticket,
    length: usize,
    array_bases: Arc<HashSet<UsageIdentity>>,
    element_types: Arc<HashSet<UsageIdentity>>,
    target: Arc<FieldTarget>,
}

pub(crate) fn ref_identity(types: &RegisteredTypes, index: u32) -> Result<UsageIdentity> {
    let va = types
        .table
        .get(index as usize)
        .context("missing IL2CPP reference descriptor")?;
    let row = crate::types::data(&types.pe, types.arch, va, 16)?;
    ensure!(row[11] == 0, "modified IL2CPP reference type");
    match row[10] {
        0x0e | 0x1c => {
            let name = if row[10] == 0xe { "String" } else { "Object" };
            let (type_def, _) = types
                .metadata
                .by_value_type_index("mscorlib", "System", name)?;
            ensure!(
                types.arch.word(row) == u64::from(type_def),
                "invalid corlib reference type"
            );
            Ok(UsageIdentity::Class { type_def })
        }
        0x12 | 0x15 | 0x1d => {
            let identity = types.class_identity(index)?;
            if let UsageIdentity::GenericClass { type_def, .. } = &identity {
                let open = types.metadata.definition_byval(*type_def)?;
                let va = types
                    .table
                    .get(open as usize)
                    .context("missing open field type")?;
                ensure!(
                    crate::types::data(&types.pe, types.arch, va, 16)?[10] == 0x12,
                    "generic value type is not a reference"
                );
            }
            Ok(identity)
        }
        tag => bail!("unsupported IL2CPP reference descriptor {tag:#x}"),
    }
}

pub(crate) fn nominal_types(types: &RegisteredTypes, index: u32) -> Result<HashSet<UsageIdentity>> {
    fn visit(
        types: &RegisteredTypes,
        index: u32,
        result: &mut HashSet<UsageIdentity>,
        path: &mut Vec<u32>,
    ) -> Result<()> {
        ensure!(
            result.len() < 256 && path.len() < 64 && !path.contains(&index),
            "invalid managed type hierarchy"
        );
        let id = ref_identity(types, index)?;
        if !result.insert(id.clone()) {
            return Ok(());
        }
        if let UsageIdentity::Class { type_def } = id {
            path.push(index);
            let parent = types.metadata.parent_type(type_def)?;
            if parent != u32::MAX {
                visit(types, parent, result, path)?;
            }
            for interface in types.metadata.object_interfaces(type_def)? {
                visit(types, interface, result, path)?;
            }
            path.pop();
        }
        Ok(())
    }
    let mut result = HashSet::new();
    visit(types, index, &mut result, &mut vec![])?;
    result.insert(UsageIdentity::Class {
        type_def: types.metadata.named_type("mscorlib", "System", "Object")?,
    });
    Ok(result)
}

struct FieldTarget {
    nominal: UsageIdentity,
    array_element: Option<(u32, UsageIdentity, bool)>,
}
impl FieldTarget {
    fn read(types: &RegisteredTypes, index: u32) -> Result<Self> {
        let nominal = ref_identity(types, index)?;
        let special = match &nominal {
            UsageIdentity::VectorClass { element } => Some((*element, true)),
            UsageIdentity::GenericClass {
                type_def,
                arguments,
            } if arguments.len() == 1 => {
                // SZ arrays implement these corlib collection interfaces. Limit
                // mutable-interface assignments to identical element identities.
                let names = [
                    ("IReadOnlyList`1", true),
                    ("IReadOnlyCollection`1", true),
                    ("IEnumerable`1", true),
                    ("IList`1", false),
                    ("ICollection`1", false),
                ];
                let mut found = None;
                for (name, covariant) in names {
                    if types
                        .metadata
                        .named_type("mscorlib", "System.Collections.Generic", name)?
                        == *type_def
                    {
                        found = Some((arguments[0], covariant));
                        break;
                    }
                }
                found
            }
            _ => None,
        };
        let array_element = if let Some((i, covariant)) = special {
            // Value-type elements are outside this reference-vector adapter.
            // The nominal class still accepts a compatible real object or null.
            let va = types
                .table
                .get(i as usize)
                .context("missing generic field argument")?;
            let tag = crate::types::data(&types.pe, types.arch, va, 16)?[10];
            if matches!(tag, 0x0e | 0x12 | 0x15 | 0x1c | 0x1d) {
                Some((i, ref_identity(types, i)?, covariant))
            } else {
                None
            }
        } else {
            None
        };
        Ok(Self {
            nominal,
            array_element,
        })
    }
    fn checked(&self, st: &Store, id: i32) -> clr::Result<Option<clr::ObjectRef>> {
        if id == 0 {
            return Ok(None);
        }
        if let Some(o) = st.instances.get(&id) {
            if o.shape.assignable.contains(&self.nominal) {
                return Ok(Some(o.root.object()));
            }
        } else if let Some(pool) = st.pools.get(&id) {
            if pool.types.contains(&self.nominal) {
                return Ok(Some(pool.root.object()));
            }
        } else if let Some(literal) = st.literals.get(&id) {
            if literal.assignable.contains(&self.nominal) {
                return Ok(Some(literal.root.object()));
            }
        } else if let Some(v) = st.vectors.get(&id) {
            if v.array_bases.contains(&self.nominal)
                || self
                    .array_element
                    .as_ref()
                    .is_some_and(|(expected, class, covariant)| {
                        Some(*expected) == v.element
                            || *covariant && v.element_types.contains(class)
                    })
            {
                return Ok(Some(v.root.object()));
            }
        } else {
            return Err(clr::Error::Host(
                "unknown or foreign managed reference".into(),
            ));
        }
        Err(clr::Error::Host(
            "incompatible or unsupported IL2CPP reference assignment".into(),
        ))
    }
}

fn allocate_vector(
    runtime: &mut Runtime,
    store: &Mutex<Store>,
    element: Option<u32>,
    length: i32,
    cached: bool,
    sources: Option<[clr::ObjectRef; 2]>,
    target: &Arc<FieldTarget>,
    array_bases: &Arc<HashSet<UsageIdentity>>,
    element_types: &Arc<HashSet<UsageIdentity>>,
) -> clr::Result<i32> {
    let mut st = lock(store)?;
    if st.heap_id != Some(runtime.heap.id()) {
        return Err(clr::Error::Host("foreign array runtime".into()));
    }
    if cached && element.is_none() {
        return Err(clr::Error::Host("unregistered singleton vector".into()));
    }
    if cached && let Some(id) = element.and_then(|e| st.empty_vectors.get(&e)) {
        return Ok(*id);
    }
    let length = usize::try_from(length)
        .map_err(|_| vector_error("OverflowException", "negative vector length"))?;
    let charge = length
        .checked_mul(std::mem::size_of::<Value>())
        .and_then(|n| n.checked_add(std::mem::size_of::<Vector>() + 64))
        .ok_or_else(|| limit("vector size overflow"))?;
    if st.tickets.len() + st.pending >= MAX_OBJECTS || charge > MAX_TOTAL.saturating_sub(st.bytes) {
        return Err(limit("managed reference array budget exhausted"));
    }
    st.vectors.try_reserve(1).map_err(limit)?;
    if cached {
        st.empty_vectors.try_reserve(1).map_err(limit)?;
    }
    st.tickets.try_reserve(1).map_err(limit)?;
    let element_type = TypeHandle::builtin(0x1c);
    runtime
        .heap
        .check_array_allocation_for_type(&element_type, length, 1, &Value::Null)?;
    let mut elements = vec![];
    elements.try_reserve_exact(length).map_err(limit)?;
    if let Some(sources) = sources {
        for object in sources {
            let ObjectData::Array {
                elements: source, ..
            } = runtime.heap.get(object)?
            else {
                return Err(clr::Error::Host("invalid CLR array source".into()));
            };
            if source.len() > length - elements.len() {
                return Err(clr::Error::Host("invalid vector copy extent".into()));
            }
            elements.extend(source.iter());
        }
        if elements.len() != length {
            return Err(clr::Error::Host("short vector copy".into()));
        }
    } else {
        elements.resize(length, Value::Null);
    }
    let object = runtime.heap.allocate(ObjectData::Array {
        element_type,
        lengths: vec![length],
        lower_bounds: vec![0],
        elements: elements.into(),
    })?;
    let root = runtime.root(object)?;
    let ObjectData::Array { elements, .. } = runtime.heap.get(object)? else {
        return Err(clr::Error::Host("empty vector allocation failed".into()));
    };
    let length = elements.len();
    let ticket = Ticket::issue(object)?;
    let id = ticket.0;
    if cached {
        st.empty_vectors
            .insert(element.expect("validated singleton element"), id);
    }
    st.tickets.insert(object, id);
    st.vectors.insert(
        id,
        Vector {
            element,
            _ticket: ticket,
            root,
            length,
            array_bases: array_bases.clone(),
            element_types: element_types.clone(),
            target: target.clone(),
        },
    );
    st.bytes += charge;
    Ok(id)
}

#[derive(Clone, Copy, Eq, PartialEq, Hash)]
pub(crate) enum VectorOp {
    New,
    Empty,
    Length,
    Concat,
    MaterializeConcat,
    Load,
    Store,
}
fn vector_error(name: &str, message: &str) -> clr::Error {
    clr::Error::Managed {
        type_name: format!("System.{name}"),
        message: message.into(),
        stack_trace: vec![],
    }
}
fn vector_access(
    rt: &mut Runtime,
    store: &Mutex<Store>,
    element: u32,
    target: &FieldTarget,
    op: VectorOp,
    args: &[Value],
) -> clr::Result<Option<Value>> {
    let st = lock(store)?;
    let id = args[0].as_i32()?;
    if id == 0 {
        return Err(vector_error("NullReferenceException", "null array"));
    }
    let v = st
        .vectors
        .get(&id)
        .ok_or_else(|| clr::Error::Host("foreign or unknown vector".into()))?;
    if st.heap_id != Some(rt.heap.id())
        || (v.element != Some(element) && !v.element_types.contains(&target.nominal))
    {
        return Err(clr::Error::Host("wrong vector type or runtime".into()));
    }
    if op == VectorOp::Length {
        return Ok(Some(Value::I32(v.length as i32)));
    }
    let value = if op == VectorOp::Store {
        let id = args[2].as_i32()?;
        if id != 0
            && !st.instances.contains_key(&id)
            && !st.vectors.contains_key(&id)
            && !st.literals.contains_key(&id)
            && !st.pools.contains_key(&id)
        {
            return Err(clr::Error::Host("foreign vector element handle".into()));
        }
        v.target
            .checked(&st, id)
            .map_err(|_| vector_error("ArrayTypeMismatchException", "incompatible array element"))?
    } else {
        None
    };
    let index = usize::try_from(args[1].as_i32()?)
        .ok()
        .filter(|i| *i < v.length)
        .ok_or_else(|| vector_error("IndexOutOfRangeException", "array index out of range"))?;
    let object = v.root.object();
    let ObjectData::Array { elements, .. } = rt.heap.get_mut(object)? else {
        return Err(clr::Error::Host("invalid vector backing".into()));
    };
    if op == VectorOp::Store {
        elements.set(index, value.map_or(Value::Null, Value::Object))?;
        return Ok(None);
    }
    let id = match elements.at(index) {
        Value::Null => 0,
        Value::Object(o) => *st
            .tickets
            .get(&o)
            .ok_or_else(|| clr::Error::Host("untracked vector element".into()))?,
        _ => return Err(clr::Error::Host("invalid vector element storage".into())),
    };
    Ok(Some(Value::I32(id)))
}

struct ReferenceField {
    class_argument: Option<u32>,
    key: (u32, u32),
    target: FieldTarget,
    receiver: Option<UsageIdentity>,
}
impl ReferenceField {
    fn access(
        &self,
        runtime: &mut Runtime,
        store: &Mutex<Store>,
        args: &[Value],
        write: bool,
    ) -> clr::Result<Option<Value>> {
        let mut st = lock(store)?;
        if st.heap_id != Some(runtime.heap.id()) {
            return Err(clr::Error::Host("foreign reference field runtime".into()));
        }
        if args.len() != usize::from(self.receiver.is_some()) + usize::from(write) {
            return Err(clr::Error::InvalidProgram(
                "invalid IL2CPP reference accessor arity".into(),
            ));
        }
        let source = if let Some(expected) = &self.receiver {
            let id = args[0].as_i32()?;
            if id == 0 {
                return Err(clr::Error::Managed {
                    type_name: "System.NullReferenceException".into(),
                    message: "null IL2CPP field receiver".into(),
                    stack_trace: vec![],
                });
            }
            let o = st
                .instances
                .get(&id)
                .ok_or_else(|| clr::Error::Host("unknown IL2CPP field receiver".into()))?;
            if !o.shape.assignable.contains(expected) {
                return Err(clr::Error::Host(
                    "incompatible IL2CPP field receiver".into(),
                ));
            }
            if let Some(regex) = &o.regex
                && (write || self.key != (o.shape.owner, regex.pattern_token))
            {
                return Err(clr::Error::Unsupported(
                    "raw reference access to the shared Regex implementation".into(),
                ));
            }
            let slot = o
                .shape
                .fields
                .iter()
                .find(|f| (f.owner, f.token) == self.key)
                .and_then(|f| f.reference)
                .ok_or_else(|| clr::Error::Host("unmapped IL2CPP reference field".into()))?;
            Some((o.root.object(), slot))
        } else {
            None
        };
        if write {
            let target = self.target.checked(&st, args[args.len() - 1].as_i32()?)?;
            if let Some((object, slot)) = source {
                let ObjectData::Array { elements, .. } = runtime.heap.get_mut(object)? else {
                    return Err(clr::Error::Host("invalid object reference storage".into()));
                };
                elements
                    .set(slot, target.map_or(Value::Null, Value::Object))
                    .map_err(|_| clr::Error::Host("invalid object reference slot".into()))?;
            } else if let Some(obj) = target {
                let root = runtime.root(obj)?;
                st.statics.try_reserve(1).map_err(limit)?;
                st.statics
                    .insert((self.key.0, self.key.1, self.class_argument), root);
            } else {
                st.statics
                    .remove(&(self.key.0, self.key.1, self.class_argument));
            }
            Ok(None)
        } else {
            let object = if let Some((object, slot)) = source {
                let ObjectData::Array { elements, .. } = runtime.heap.get(object)? else {
                    return Err(clr::Error::Host("invalid object reference storage".into()));
                };
                match elements.get(slot) {
                    Some(Value::Null) => None,
                    Some(Value::Object(o)) => Some(o),
                    _ => return Err(clr::Error::Host("invalid object reference slot".into())),

                }
            } else {
                st.statics
                    .get(&(self.key.0, self.key.1, self.class_argument))
                    .map(|r| r.object())
            };
            let id = object
                .map(|o| {
                    st.tickets
                        .get(&o)
                        .copied()
                        .ok_or_else(|| clr::Error::Host("untracked managed reference".into()))
                })
                .transpose()?
                .unwrap_or(0);
            Ok(Some(Value::I32(id)))
        }
    }
}

impl ManagedObjects {
    fn bind_domain(&self, heap: u64, types: &RegisteredTypes) -> Result<()> {
        let mut st = lock(&self.store)?;
        ensure!(
            st.registration
                .as_ref()
                .is_none_or(|old| Arc::ptr_eq(old, &types.registration_id))
                && st.heap_id.is_none_or(|old| old == heap),
            "foreign managed object domain"
        );
        st.registration
            .get_or_insert_with(|| types.registration_id.clone());
        st.heap_id = Some(heap);
        Ok(())
    }
    pub(crate) fn read_initialized_empty(&self, vm:&mut ImageRuntime, element:u32)->Result<MethodHandle>{
        let store=self.store.clone();
        Ok(vm.shared_runtime().lock()?.define_scalar_factory(move |rt|{
            let st=lock(&store)?;
            st.empty_vectors.get(&element).copied().filter(|_|st.heap_id==Some(rt.heap.id())).ok_or_else(||clr::Error::Host("empty vector static read before class initialization".into()))
        })?)
    }
    pub(crate) fn link_empty(
        &mut self,
        vm: &mut ImageRuntime,
        types: &RegisteredTypes,
        element: u32,
    ) -> Result<MethodHandle> {
        self.link_vector(vm, types, element, VectorOp::Empty)
    }
    pub(crate) fn link_vector(
        &mut self,
        vm: &mut ImageRuntime,
        types: &RegisteredTypes,
        element: u32,
        op: VectorOp,
    ) -> Result<MethodHandle> {
        let shared = vm.shared_runtime();
        let mut runtime = shared.lock()?;
        self.bind_domain(runtime.heap.id(), types)?;
        if let Some(m) = self.vector_methods.get(&(element, op)) {
            return Ok(m.clone());
        }
        ensure!(
            self.vector_methods.len() < 4096,
            "managed empty-array link limit"
        );
        let va = types
            .table
            .get(element as usize)
            .context("invalid empty array element index")?;
        let row = crate::types::data(&types.pe, types.arch, va, 16)?;
        ensure!(
            row[8..10] == [0, 0] && types.registered_index(3, va)? == element,
            "expected canonical vector element descriptor"
        );
        let elements = Arc::new(nominal_types(types, element)?);
        let array = types
            .metadata
            .by_value_type_index("mscorlib", "System", "Array")?
            .1;
        let bases = Arc::new(nominal_types(types, array)?);
        self.vector_methods.try_reserve(1)?;
        let store = self.store.clone();
        let target = Arc::new(FieldTarget::read(types, element)?);
        let method = match op {
            VectorOp::New | VectorOp::Empty => {
                let singleton = op == VectorOp::Empty;
                runtime.define_scalar_callback(
                    usize::from(!singleton),
                    true,
                    Arc::new(move |rt, args| {
                        let len = if singleton { 0 } else { args[0].as_i32()? };
                        Ok(Some(Value::I32(allocate_vector(
                            rt,
                            &store,
                            Some(element),
                            len,
                            singleton,
                            None,
                            &target,
                            &bases,
                            &elements,
                        )?)))
                    }),
                )?
            }
            VectorOp::Concat | VectorOp::MaterializeConcat => {
                let materialize = op == VectorOp::MaterializeConcat;
                runtime.define_scalar_callback(
                    2,
                    materialize,
                    Arc::new(move |rt, args| {
                        let (sources, len) = {
                            let st = lock(&store)?;
                            if st.heap_id != Some(rt.heap.id()) {
                                return Err(clr::Error::Host("foreign LINQ enumeration".into()));
                            }
                            let source = |arg: &Value, name: &str| -> clr::Result<&Vector> {
                                let id = arg.as_i32()?;
                                if id == 0 {
                                    return Err(vector_error("ArgumentNullException", name));
                                }
                                let v = st.vectors.get(&id).ok_or_else(|| {
                                    clr::Error::Host(
                                        "LINQ source requires a supported enumerator".into(),
                                    )
                                })?;
                                if !v.element_types.contains(&target.nominal) {
                                    return Err(clr::Error::Host(
                                        "incompatible LINQ element type".into(),
                                    ));
                                }
                                Ok(v)
                            };
                            let [first, second] = args else {
                                return Err(clr::Error::InvalidProgram(
                                    "invalid LINQ source count".into(),
                                ));
                            };
                            let first = source(first, "first")?;
                            let second = source(second, "second")?;
                            let length = first
                                .length
                                .checked_add(second.length)
                                .ok_or_else(|| limit("oversized LINQ source"))?;
                            ([first.root.object(), second.root.object()], length)
                        };
                        if !materialize {
                            return Ok(None);
                        }
                        let length = i32::try_from(len).map_err(|_| {
                            vector_error("OverflowException", "concatenated array length")
                        })?;
                        Ok(Some(Value::I32(allocate_vector(
                            rt,
                            &store,
                            Some(element),
                            length,
                            false,
                            Some(sources),
                            &target,
                            &bases,
                            &elements,
                        )?)))
                    }),
                )?
            }
            _ => {
                let args = match op {
                    VectorOp::Length => 1,
                    VectorOp::Load => 2,
                    VectorOp::Store => 3,
                    _ => unreachable!(),
                };
                runtime.define_scalar_callback(
                    args,
                    op != VectorOp::Store,
                    Arc::new(move |rt, args| vector_access(rt, &store, element, &target, op, args)),
                )?
            }
        };
        self.vector_methods.insert((element, op), method.clone());
        Ok(method)
    }
    // The caller validates FieldDef, owner and T before linking a closed static.
    pub(crate) fn closed_reference_accessors(
        &mut self,
        vm: &mut ImageRuntime,
        types: &RegisteredTypes,
        owner: u32,
        arg: u32,
        token: u32,
    ) -> Result<[MethodHandle; 2]> {
        let shared = vm.shared_runtime();
        let mut runtime = shared.lock()?;
        self.bind_domain(runtime.heap.id(), types)?;
        let access = Arc::new(ReferenceField {
            class_argument: Some(arg),
            key: (owner, token),
            target: FieldTarget::read(types, arg)?,
            receiver: None,
        });
        let mut link = |write: bool| {
            let store = self.store.clone();
            let access = access.clone();
            runtime.define_scalar_callback(
                usize::from(write),
                !write,
                Arc::new(move |rt, args| access.access(rt, &store, args, write)),
            )
        };
        Ok([link(false)?, link(true)?])
    }
    pub(crate) fn link_ref_field(
        &mut self,
        vm: &mut ImageRuntime,
        types: &RegisteredTypes,
        owner: u32,
        offset: u32,
        static_field: bool,
        write: bool,
    ) -> Result<MethodHandle> {
        let shared = vm.shared_runtime();
        let mut runtime = shared.lock()?;
        self.bind_domain(runtime.heap.id(), types)?;
        let key = (owner, offset, static_field, write);
        if let Some(m) = self.field_methods.get(&key) {
            return Ok(m.clone());
        }
        ensure!(
            self.field_methods.len() < 4096,
            "managed reference field link limit"
        );
        let field = if static_field {
            types.class_layout(owner)?.static_field_at(offset)?.clone()
        } else {
            let (object, object_index) = types
                .metadata
                .by_value_type_index("mscorlib", "System", "Object")?;
            let mut current = owner;
            let mut seen = HashSet::new();
            let mut found = None;
            loop {
                ensure!(
                    seen.len() < 128 && seen.insert(current),
                    "invalid instance field ancestry"
                );
                for f in types.class_layout(current)?.fields {
                    if f.storage == (FieldStorage::Instance { offset }) {
                        ensure!(
                            found.replace(f).is_none(),
                            "ambiguous instance field offset"
                        );
                    }
                }
                if current == object {
                    break;
                }
                let parent = types.metadata.parent_type(current)?;
                current = if parent == object_index {
                    object
                } else {
                    types.class_definition(parent)?
                };
            }
            found.context("unknown instance field offset")?
        };
        ensure!(
            field.width == Some(8) && field.type_modifiers == 0 && field.attributes & 0x100 == 0,
            "unsupported managed reference field storage"
        );
        let access = ReferenceField {
            class_argument: None,
            key: (field.owner, field.token),
            target: FieldTarget::read(types, field.type_index)?,
            receiver: (!static_field).then_some(UsageIdentity::Class { type_def: owner }),
        };
        self.field_methods.try_reserve(1)?;
        let store = self.store.clone();
        let callback = Arc::new(move |rt: &mut Runtime, args: &[Value]| {
            access.access(rt, &store, args, write)
        });
        let m = runtime.define_scalar_callback(
            usize::from(!static_field) + usize::from(write),
            !write,
            callback,
        )?;
        self.field_methods.insert(key, m.clone());
        Ok(m)
    }
}

#[cfg(test)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FieldValue {
    Scalar(Vec<u8>),
    Reference(Option<clr::ObjectRef>),
}
#[cfg(test)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct InstanceField {
    pub token: u32,
    pub owner: u32,
    pub offset: u32,
    pub value: FieldValue,
}
#[cfg(test)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct InstanceSnapshot {
    pub type_def: u32,
    pub fields: Vec<InstanceField>,
}
#[cfg(test)]
impl ManagedObjects {
    pub(crate) fn static_reference(&self, owner: u32, field_token: u32) -> Result<Option<i32>> {
        let st = lock(&self.store)?;
        st.statics
            .get(&(owner, field_token, None))
            .map(|r| {
                st.tickets
                    .get(&r.object())
                    .copied()
                    .context("untracked static reference")
            })
            .transpose()
    }
    pub(crate) fn vector(&self, reference: clr::ObjectRef) -> Result<(u32, usize)> {
        let st = lock(&self.store)?;
        let id = st
            .tickets
            .get(&reference)
            .context("foreign or unknown vector")?;
        let v = st.vectors.get(id).context("expected vector")?;
        Ok((
            v.element.context("vector element is RGCTX-inflated")?,
            v.length,
        ))
    }
    pub(crate) fn vector_elements(
        &self,
        runtime: &Runtime,
        element: u32,
        length: usize,
    ) -> Result<Vec<Vec<i32>>> {
        let st = lock(&self.store)?;
        st.vectors
            .values()
            .filter(|v| (v.element, v.length) == (Some(element), length))
            .map(|v| {
                let ObjectData::Array { elements, .. } = runtime.heap.get(v.root.object())? else {
                    bail!("invalid vector backing");
                };
                elements
                    .iter()
                    .map(|v| match v {
                        Value::Null => Ok(0),
                        Value::Object(o) => {
                            st.tickets.get(o).copied().context("missing vector element")
                        }
                        _ => bail!("invalid vector state"),
                    })
                    .collect()
            })
            .collect()
    }
    pub(crate) fn instances(&self, owner: u32) -> Result<Vec<i32>> {
        let st = lock(&self.store)?;
        let mut ids = st
            .instances
            .iter()
            .filter(|(_, o)| o.shape.owner == owner)
            .map(|(k, _)| *k)
            .collect::<Vec<_>>();
        ids.sort_unstable();
        Ok(ids)
    }
    pub(crate) fn inspect(&self, runtime: &Runtime, handle: i32) -> Result<InstanceSnapshot> {
        let st = lock(&self.store)?;
        ensure!(
            st.heap_id == Some(runtime.heap.id()),
            "foreign IL2CPP object domain"
        );
        let instance = st
            .instances
            .get(&handle)
            .context("unknown IL2CPP managed object")?;
        let ObjectData::Array { elements, .. } = runtime.heap.get(instance.root.object())? else {
            bail!("invalid guest reference storage")
        };
        let mut fields = Vec::new();
        for f in &instance.shape.fields {
            let value = if let Some(i) = f.reference {
                let value = elements.get(i).context("invalid reference slot")?;
                FieldValue::Reference(match value {
                    Value::Null => None,
                    Value::Object(o) => Some(*o),
                    _ => bail!("invalid reference field value"),
                })
            } else {
                let offset = (f.offset - HEADER) as usize;
                FieldValue::Scalar(instance.bytes[offset..offset + f.width as usize].to_vec())
            };
            fields.push(InstanceField {
                owner: f.owner,
                token: f.token,
                offset: f.offset,
                value,
            });
        }
        Ok(InstanceSnapshot {
            type_def: instance.shape.owner,
            fields,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Metadata;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
    };

    #[test]
    fn collection_during_initializer_and_failed_publication_keep_root_counts_correct() -> Result<()>
    {
        let vm = ImageRuntime::new(Default::default());
        let shared = vm.shared_runtime();
        let mut clr = shared.lock()?;
        let store = Arc::new(Mutex::new(Store {
            heap_id: Some(clr.heap.id()),
            ..Default::default()
        }));
        let shape = Arc::new(Shape {
            owner: 7,
            assignable: Default::default(),
            payload: 0,
            charge: 32,
            references: 0,
            fields: vec![],
        });
        let called = Arc::new(AtomicUsize::new(0));
        let saved = called.clone();
        let success = clr.define_scalar_runtime_action(move |rt| {
            assert_eq!(rt.heap.stats().rooted_objects, 1);
            rt.collect_garbage()?;
            saved.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })?;
        let id = allocate(&mut clr, &store, &shape, Some(&success))?;
        assert!(id < 0);
        assert_eq!(called.load(Ordering::Relaxed), 1);
        clr.collect_garbage()?;
        let root = lock(&store)?.instances.get(&id).unwrap().root.object();
        assert!(clr.heap.is_live(root));
        let failure = clr.define_scalar_runtime_action(|rt| {
            assert_eq!(rt.heap.stats().rooted_objects, 2);
            rt.collect_garbage()?;
            Err(clr::Error::Host("initializer failed".into()))
        })?;
        assert!(allocate(&mut clr, &store, &shape, Some(&failure)).is_err());
        assert_eq!(clr.heap.stats().rooted_objects, 1);
        assert_eq!(lock(&store)?.instances.len(), 1);
        assert_eq!(lock(&store)?.pending, 0);
        assert_eq!(lock(&store)?.bytes, 32);
        {
            let mut st = lock(&store)?;
            st.bytes = MAX_TOTAL;
        }
        assert!(allocate(&mut clr, &store, &shape, Some(&success)).is_err());
        assert_eq!(called.load(Ordering::Relaxed), 1);
        drop(store);
        clr.collect_garbage()?;
        assert!(!clr.heap.is_live(root));
        Ok(())
    }

    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT"]
    fn original_resolver_allocation_has_the_exact_type_defaults_and_domain_ownership() -> Result<()>
    {
        let dir = PathBuf::from(std::env::var_os("ROOM_GIRL_ROOT").context("ROOM_GIRL_ROOT")?);
        let original = fs::read(dir.join("GameAssembly.dll"))?;
        let bytes = fs::read(dir.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        let md = Metadata::parse(&bytes)?;
        let types = RegisteredTypes::parse(&md, &original)?;
        let owner = md
            .by_value_type_index(
                "MessagePack.dll",
                "MessagePack.Resolvers",
                "StaticCompositeResolver",
            )?
            .0;
        let mut vm = ImageRuntime::new(Default::default());
        let shared = vm.shared_runtime();
        let guard = shared.lock()?.define_scalar_action(|| Ok(()))?;
        let mut objects = ManagedObjects::default();
        let factory = objects.allocator(&mut vm, &types, owner, guard.clone())?;
        assert_eq!(
            objects.allocator(&mut vm, &types, owner, guard.clone())?,
            factory
        );
        let a = vm.invoke(factory.clone(), &[])?.unwrap().as_i32()?;
        let b = vm.invoke(factory, &[])?.unwrap().as_i32()?;
        assert_ne!(a, b);
        assert_eq!(objects.instances(owner)?.len(), 2);
        shared.lock()?.collect_garbage()?;
        let a = objects.inspect(&shared.lock()?, a)?;
        assert_eq!((a.type_def, a.fields.len()), (6148, 3));
        assert_eq!(
            a.fields
                .iter()
                .map(|f| (f.owner, f.token, f.offset))
                .collect::<Vec<_>>(),
            [
                (6148, 0x0400018e, 16),
                (6148, 0x0400018f, 24),
                (6148, 0x04000190, 32)
            ]
        );
        assert_eq!(a.fields[0].value, FieldValue::Scalar(vec![0]));
        assert_eq!(a.fields[1].value, FieldValue::Reference(None));
        assert_eq!(a.fields[2].value, FieldValue::Reference(None));
        assert!(objects.inspect(&shared.lock()?, 0).is_err());
        let mut other = ImageRuntime::new(Default::default());
        assert!(objects.inspect(&other.shared_runtime().lock()?, b).is_err());
        assert!(
            objects
                .allocator(&mut other, &types, owner, guard.clone())
                .is_err()
        );
        let other_runtime = other.shared_runtime();
        let other_guard = other_runtime.lock()?.define_scalar_action(|| Ok(()))?;
        let mut other_objects = ManagedObjects::default();
        let other_factory = other_objects.allocator(&mut other, &types, owner, other_guard)?;
        let foreign = other.invoke(other_factory, &[])?.unwrap().as_i32()?;
        assert_ne!(foreign, b);
        assert!(objects.inspect(&shared.lock()?, foreign).is_err());
        assert!(other_objects.inspect(&other_runtime.lock()?, b).is_err());
        // Interface, primitive value and specialized CLR string storage.
        for bad in [
            5986,
            md.by_value_type_index("mscorlib.dll", "System", "Int32")?.0,
            md.by_value_type_index("mscorlib.dll", "System", "String")?
                .0,
        ] {
            assert!(
                objects
                    .allocator(&mut vm, &types, bad, guard.clone())
                    .is_err()
            );
        }
        Ok(())
    }
    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT"]
    fn original_empty_vectors_reference_field_roundtrips_reject_invalid_assignments() -> Result<()>
    {
        let root = PathBuf::from(std::env::var_os("ROOM_GIRL_ROOT").context("ROOM_GIRL_ROOT")?);
        let pe = fs::read(root.join("GameAssembly.dll"))?;
        let bytes = fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        let md = Metadata::parse(&bytes)?;
        let ty = RegisteredTypes::parse(&md, &pe)?;
        let (mut vm, mut objects) = (
            ImageRuntime::new(Default::default()),
            ManagedObjects::default(),
        );
        let call = |vm: &mut ImageRuntime, m: &MethodHandle, ids: &[i32]| -> Result<Option<i32>> {
            Ok(vm
                .invoke(
                    m.clone(),
                    &ids.iter().copied().map(Value::I32).collect::<Vec<_>>(),
                )?
                .map(|v| v.as_i32())
                .transpose()?)
        };
        let guard = vm
            .shared_runtime()
            .lock()?
            .define_scalar_action(|| Ok(()))?;
        let factory = objects.allocator(&mut vm, &ty, 6148, guard.clone())?;
        let generated = objects.allocator(&mut vm, &ty, 13004, guard)?;
        let resolver = call(&mut vm, &factory, &[])?.unwrap();
        let generated = call(&mut vm, &generated, &[])?.unwrap();
        let formatter_arr = objects.link_empty(&mut vm, &ty, 29643)?;
        let resolver_arr = objects.link_empty(&mut vm, &ty, 29522)?;
        let generated_element = md.definition_byval(13004)?;
        let generated_arr = objects.link_empty(&mut vm, &ty, generated_element)?;
        let new = objects.link_vector(&mut vm, &ty, 29522, VectorOp::New)?;
        let new_generated = objects.link_vector(&mut vm, &ty, generated_element, VectorOp::New)?;
        let load = objects.link_vector(&mut vm, &ty, 29522, VectorOp::Load)?;
        let store = objects.link_vector(&mut vm, &ty, 29522, VectorOp::Store)?;
        let len = objects.link_vector(&mut vm, &ty, 29522, VectorOp::Length)?;
        let arr = call(&mut vm, &new, &[2])?.unwrap();
        assert_ne!(call(&mut vm, &new, &[2])?, Some(arr));
        assert_ne!(
            call(&mut vm, &new, &[0])?,
            call(&mut vm, &resolver_arr, &[])?
        );
        assert_eq!(call(&mut vm, &len, &[arr])?, Some(2));
        assert_eq!(call(&mut vm, &load, &[arr, 0])?, Some(0));
        assert_eq!(call(&mut vm, &store, &[arr, 1, generated])?, None);
        vm.shared_runtime().lock()?.collect_garbage()?;
        assert_eq!(call(&mut vm, &load, &[arr, 1])?, Some(generated));
        let concat = objects.link_vector(&mut vm, &ty, 29522, VectorOp::Concat)?;
        let materialize = objects.link_vector(&mut vm, &ty, 29522, VectorOp::MaterializeConcat)?;
        let right = call(&mut vm, &new, &[1])?.unwrap();
        call(&mut vm, &concat, &[arr, right])?;
        call(&mut vm, &store, &[right, 0, resolver])?;
        let joined = call(&mut vm, &materialize, &[arr, right])?.unwrap();
        assert_eq!(call(&mut vm, &len, &[joined])?, Some(3));
        assert_eq!(call(&mut vm, &load, &[joined, 0])?, Some(0));
        assert_eq!(call(&mut vm, &load, &[joined, 1])?, Some(generated));
        assert_eq!(call(&mut vm, &load, &[joined, 2])?, Some(resolver));
        call(&mut vm, &store, &[right, 0, 0])?;
        assert_eq!(call(&mut vm, &load, &[joined, 2])?, Some(resolver));
        assert!(
            format!("{:#}", call(&mut vm, &concat, &[0, right]).unwrap_err())
                .contains("ArgumentNullException")
        );
        let empty = call(&mut vm, &resolver_arr, &[])?.unwrap();
        let joined_empty = call(&mut vm, &materialize, &[empty, empty])?.unwrap();
        assert_ne!(empty, joined_empty);
        assert_eq!(call(&mut vm, &len, &[joined_empty])?, Some(0));
        let covariant = call(&mut vm, &new_generated, &[2])?.unwrap();
        assert_eq!(call(&mut vm, &store, &[covariant, 0, generated])?, None);
        for (method, args, error) in [
            (&new, vec![-1], "OverflowException"),
            (&new, vec![i32::MAX], "budget"),
            (&load, vec![arr, -1], "IndexOutOfRangeException"),
            (&load, vec![arr, 2], "IndexOutOfRangeException"),
            (&store, vec![arr, 2, 0], "IndexOutOfRangeException"),
            (
                &store,
                vec![covariant, 0, resolver],
                "ArrayTypeMismatchException",
            ),
            (&store, vec![arr, 1, arr], "ArrayTypeMismatchException"),
            (&load, vec![0, 0], "NullReferenceException"),
        ] {
            let why = format!("{:#}", call(&mut vm, method, &args).unwrap_err());
            assert!(why.contains(error), "{why}");
        }
        assert_eq!(call(&mut vm, &load, &[arr, 1])?, Some(generated));
        assert_eq!(call(&mut vm, &store, &[arr, 1, 0])?, None);
        assert_eq!(call(&mut vm, &load, &[arr, 1])?, Some(0));
        let formatters = call(&mut vm, &formatter_arr, &[])?.unwrap();
        assert_eq!(call(&mut vm, &formatter_arr, &[])?, Some(formatters));
        let resolvers = call(&mut vm, &resolver_arr, &[])?.unwrap();
        let generated_array = call(&mut vm, &generated_arr, &[])?.unwrap();
        assert_ne!(formatters, resolvers);
        let get_instance = objects.link_ref_field(&mut vm, &ty, 6148, 0, true, false)?;
        let set_instance = objects.link_ref_field(&mut vm, &ty, 6148, 0, true, true)?;
        let get_formatters = objects.link_ref_field(&mut vm, &ty, 6148, 24, false, false)?;
        let set_formatters = objects.link_ref_field(&mut vm, &ty, 6148, 24, false, true)?;
        let get_resolvers = objects.link_ref_field(&mut vm, &ty, 6148, 32, false, false)?;
        let set_resolvers = objects.link_ref_field(&mut vm, &ty, 6148, 32, false, true)?;
        let set_generated = objects.link_ref_field(&mut vm, &ty, 13004, 0, true, true)?;
        let get_generated = objects.link_ref_field(&mut vm, &ty, 13004, 0, true, false)?;
        assert_eq!(call(&mut vm, &get_instance, &[])?, Some(0));
        assert_eq!(call(&mut vm, &get_formatters, &[resolver])?, Some(0));
        assert_eq!(call(&mut vm, &set_instance, &[resolver])?, None);
        assert_eq!(call(&mut vm, &set_generated, &[generated])?, None); // IFormatterResolver interface
        assert_eq!(
            call(&mut vm, &set_formatters, &[resolver, formatters])?,
            None
        );
        assert_eq!(call(&mut vm, &set_resolvers, &[resolver, resolvers])?, None);
        vm.shared_runtime().lock()?.collect_garbage()?;
        assert_eq!(call(&mut vm, &get_instance, &[])?, Some(resolver));
        assert_eq!(call(&mut vm, &get_generated, &[])?, Some(generated));
        assert_eq!(
            call(&mut vm, &get_formatters, &[resolver])?,
            Some(formatters)
        );
        assert_eq!(call(&mut vm, &get_resolvers, &[resolver])?, Some(resolvers));
        for bad in [resolvers, resolver, i32::MAX] {
            assert!(call(&mut vm, &set_formatters, &[resolver, bad]).is_err());
            assert_eq!(
                call(&mut vm, &get_formatters, &[resolver])?,
                Some(formatters)
            );
        }
        // GeneratedResolver[] -> IReadOnlyList<IFormatterResolver> (reference covariance).
        assert_eq!(
            call(&mut vm, &set_resolvers, &[resolver, generated_array])?,
            None
        );
        assert_eq!(
            call(&mut vm, &get_resolvers, &[resolver])?,
            Some(generated_array)
        );
        assert!(call(&mut vm, &set_instance, &[generated]).is_err());
        assert_eq!(call(&mut vm, &get_instance, &[])?, Some(resolver));
        assert!(call(&mut vm, &set_formatters, &[generated, formatters]).is_err());
        assert!(call(&mut vm, &get_formatters, &[0]).is_err());
        let snapshot = objects.inspect(&vm.shared_runtime().lock()?, resolver)?;
        let FieldValue::Reference(Some(ref_slot)) = snapshot.fields[1].value else {
            bail!("missing stored array")
        };
        assert_eq!(objects.vector(ref_slot)?, (29643, 0));
        let other = ImageRuntime::new(Default::default());
        let mut other_vm = other;
        let mut other_store = ManagedObjects::default();
        let other_empty = other_store.link_empty(&mut other_vm, &ty, 29643)?;
        let foreign = call(&mut other_vm, &other_empty, &[])?.unwrap();
        assert_ne!(foreign, formatters);
        assert!(call(&mut vm, &load, &[foreign, 0]).is_err());
        assert!(call(&mut vm, &store, &[arr, 1, foreign]).is_err());
        assert!(call(&mut vm, &set_formatters, &[resolver, foreign]).is_err());
        assert_eq!(
            call(&mut vm, &get_formatters, &[resolver])?,
            Some(formatters)
        );
        assert_eq!(call(&mut vm, &set_formatters, &[resolver, 0])?, None);
        assert_eq!(call(&mut vm, &get_formatters, &[resolver])?, Some(0));
        assert_eq!(call(&mut vm, &set_instance, &[0])?, None);
        assert_eq!(call(&mut vm, &get_instance, &[])?, Some(0));
        Ok(())
    }
}

#[cfg(test)]
impl ManagedObjects {
    // Provide an opaque, domain-owned scene component reference for testing
    // static assignment and collection without constructing a Unity scene.
    pub(crate) fn fixture_component(
        &mut self,
        vm: &mut ImageRuntime,
        types: &RegisteredTypes,
        ty: u32,
    ) -> Result<i32> {
        let shared = vm.shared_runtime();
        let mut rt = shared.lock()?;
        self.bind_domain(rt.heap.id(), types)?;
        let shape = Arc::new(Shape {
            owner: ty,
            assignable: HashSet::from([UsageIdentity::Class { type_def: ty }]),
            payload: 0,
            charge: HEADER as usize + std::mem::size_of::<Instance>(),
            references: 0,
            fields: vec![],
        });
        Ok(allocate(&mut rt, &self.store, &shape, None)?)
    }
}
