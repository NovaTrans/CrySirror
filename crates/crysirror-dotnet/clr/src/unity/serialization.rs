//! Typed, owned snapshots of selected guest fields.
//!
//! This is a managed-state format, not Unity's asset or scene format. It uses
//! the public/SerializeField selection policy, preserves UTF-16 and floating
//! point bits, and supports inline structs, enums, vectors and `List<T>`. Nested
//! containers and 64-bit enums are useful here even though Unity's own field
//! serializer imposes narrower rules. Managed-reference graphs, arbitrary
//! classes, engine objects, dictionaries and native pointers are rejected.
//! Arrays and lists are copied by value; shared container identity is not kept.

use crate::fast_hash::{HashMap, HashSet};

use crate::heap::{ObjectData, RootedObject};
use crate::value::{FieldHandle, StructValue};
use crate::{Error, ObjectRef, Result, Runtime, TypeHandle, Value};

mod graph;
pub use graph::{
    capture_graph, migrate_graph, restore_graph, GraphField, GraphFieldMigration, GraphMigration,
    GraphNode, GraphTypeMigration, GraphValue, SerializedGraph,
};

/// Assembly/type identity without runtime-local ids or metadata tokens.
/// The assembly's full metadata identity is retained, so versions, cultures,
/// content types and signing identities cannot be mistaken for one another.
/// Public-key tokens distinguish identities; they do not verify signatures.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SerializedType {
    pub assembly: String,
    pub version: [u16; 4],
    pub culture: String,
    pub public_key_token: Option<[u8; 8]>,
    pub content_type: u32,
    pub name: String,
    pub generic_arguments: Vec<SerializedType>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SerializedField {
    pub declaring_type: SerializedType,
    pub name: String,
    pub field_type: SerializedType,
    pub value: SerializedValue,
}

/// The variants retain declared scalar types. Single/Double store IEEE bits
/// rather than host floats, retaining signed zero and all NaN payloads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SerializedValue {
    Null,
    Bool(bool),
    Char(u16),
    I8(i8),
    U8(u8),
    I16(i16),
    U16(u16),
    I32(i32),
    U32(u32),
    I64(i64),
    U64(u64),
    Single(u32),
    Double(u64),
    String(Vec<u16>),
    Enum {
        ty: SerializedType,
        underlying: Box<SerializedValue>,
    },
    Struct {
        ty: SerializedType,
        fields: Vec<SerializedField>,
    },
    Array {
        element_type: SerializedType,
        elements: Vec<SerializedValue>,
    },
    List {
        element_type: SerializedType,
        elements: Vec<SerializedValue>,
    },
}

/// An owned snapshot that remains valid after the source runtime is destroyed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SerializedState {
    pub ty: SerializedType,
    pub fields: Vec<SerializedField>,
}

/// Host-selected bounds on snapshot traversal and allocation. Depth is also
/// capped at 128 to keep recursive Rust traversal within a bounded stack.
#[derive(Clone, Copy, Debug)]
pub struct SerializationLimits {
    pub max_depth: usize,
    pub max_nodes: usize,
    pub max_collection_length: usize,
    /// Total UTF-16 units in all string values, including repeated aliases.
    pub max_string_units: usize,
}

impl Default for SerializationLimits {
    fn default() -> Self {
        Self {
            max_depth: 64,
            max_nodes: 1_000_000,
            max_collection_length: 1_000_000,
            max_string_units: 4_000_000,
        }
    }
}

struct Budget {
    limits: SerializationLimits,
    nodes: usize,
    string_units: usize,
}

impl Budget {
    fn new(limits: SerializationLimits) -> Result<Self> {
        if limits.max_depth > 128 {
            return Err(Error::ResourceLimit(
                "snapshot depth cannot exceed 128".into(),
            ));
        }
        Ok(Self {
            limits,
            nodes: 0,
            string_units: 0,
        })
    }

    fn node(&mut self, depth: usize) -> Result<()> {
        if depth > self.limits.max_depth || self.nodes >= self.limits.max_nodes {
            return Err(Error::ResourceLimit(
                "snapshot depth/node budget exceeded".into(),
            ));
        }
        self.nodes += 1;
        Ok(())
    }

    fn collection(&self, length: usize) -> Result<()> {
        if length > self.limits.max_collection_length
            || length > self.limits.max_nodes.saturating_sub(self.nodes)
        {
            return Err(Error::ResourceLimit(
                "snapshot collection budget exceeded".into(),
            ));
        }
        Ok(())
    }

    fn string(&mut self, length: usize) -> Result<()> {
        self.string_units = self
            .string_units
            .checked_add(length)
            .ok_or_else(|| Error::ResourceLimit("snapshot string size overflow".into()))?;
        if self.string_units > self.limits.max_string_units {
            return Err(Error::ResourceLimit(
                "snapshot string budget exceeded".into(),
            ));
        }
        Ok(())
    }
}

fn mismatch(message: impl Into<String>) -> Error {
    Error::Host(format!("snapshot schema/type mismatch: {}", message.into()))
}

fn unsupported(runtime: &Runtime, ty: &TypeHandle) -> Error {
    Error::Unsupported(format!(
        "managed-state serialization for {}",
        runtime
            .type_name(ty)
            .unwrap_or_else(|_| "invalid type".into())
    ))
}

fn require_vector(runtime: &Runtime, ty: &TypeHandle) -> Result<()> {
    if !runtime.is_vector_type(ty) {
        return Err(Error::Unsupported(
            "snapshot arrays require vectors (T[]); multidimensional array schemas, including T[*], are unsupported"
                .into(),
        ));
    }
    Ok(())
}

fn type_id(runtime: &Runtime, ty: &TypeHandle) -> Result<SerializedType> {
    fn identity(runtime: &Runtime, ty: &TypeHandle, depth: usize) -> Result<SerializedType> {
        if depth > 128 {
            return Err(Error::TypeLoad("recursive snapshot type identity".into()));
        }
        if let Some((element, rank)) = runtime.array_types.get(ty) {
            // Reject unsupported array schemas before values (including null)
            // are considered, also inside generic arguments or nested arrays.
            require_vector(runtime, ty)?;
            return Ok(SerializedType {
                assembly: "<array>".into(),
                version: [0; 4],
                culture: String::new(),
                public_key_token: None,
                content_type: 0,
                name: format!("rank{rank}"),
                generic_arguments: vec![identity(runtime, element, depth + 1)?],
            });
        }
        let (assembly, version, culture, public_key_token, content_type) = if ty.is_builtin() {
            ("<intrinsic>".into(), [0; 4], String::new(), None, 0)
        } else {
            let identity = runtime.assembly(ty.assembly)?.identity()?;
            (
                identity.name,
                identity.version,
                identity.culture,
                identity.public_key_token,
                identity.content_type,
            )
        };
        Ok(SerializedType {
            assembly,
            version,
            culture,
            public_key_token,
            content_type,
            name: (runtime.base_type_name(ty)?).into(),
            generic_arguments: ty
                .generic_args
                .iter()
                .map(|arg| identity(runtime, arg, depth + 1))
                .collect::<Result<Vec<_>>>()?,
        })
    }
    identity(runtime, ty, 0)
}

/// Select exact field identities base-to-derived, including loaded base classes
/// in other assemblies. Hidden same-name fields retain separate identities.
/// Selection alone does not assert that every selected type is serializable.
pub fn serialized_field_handles(
    runtime: &mut Runtime,
    ty: &TypeHandle,
) -> Result<Vec<FieldHandle>> {
    let mut chain = Vec::new();
    let mut current = Some(ty.clone());
    let mut seen = HashSet::default();
    while let Some(owner) = current {
        if owner.is_builtin() {
            break;
        }
        if chain.len() >= 128 || !seen.insert(owner.clone()) {
            return Err(Error::TypeLoad(
                "cyclic or excessively deep snapshot inheritance".into(),
            ));
        }
        let definition = runtime
            .assembly(owner.assembly)?
            .type_def(owner.token)?
            .clone();
        current = definition
            .extends
            .map(|token| runtime.resolve_type(owner.assembly, token, &owner.generic_args, &[]))
            .transpose()?;
        chain.push(owner);
    }
    chain.reverse();
    let mut fields = Vec::new();
    for owner in chain {
        let assembly = runtime.assembly(owner.assembly)?;
        for token in &assembly.type_def(owner.token)?.fields {
            let field = assembly.field(*token)?;
            if field.flags & (0x10 | 0x20 | 0x40 | 0x80) != 0 {
                continue;
            }
            if field.flags & 7 == 6
                || assembly.has_custom_attribute(*token, "UnityEngine.SerializeField")?
                || assembly.has_custom_attribute(*token, "UnityEngine.SerializeReference")?
            {
                fields.push(FieldHandle::new(owner.assembly, *token, owner.clone()));
            }
        }
    }
    Ok(fields)
}

fn field_schema(runtime: &mut Runtime, field: &FieldHandle) -> Result<(String, TypeHandle)> {
    let assembly = runtime.assembly(field.assembly)?;
    if assembly.has_custom_attribute(field.token, "UnityEngine.SerializeReference")? {
        return Err(Error::Unsupported(
            "SerializeReference graphs require identity-preserving serialization".into(),
        ));
    }
    let definition = assembly.field(field.token)?.clone();
    let ty = runtime.resolve_sig(
        field.assembly,
        &definition.ty,
        &field.owner.generic_args,
        &[],
    )?;
    Ok((definition.name, ty))
}

fn enum_underlying(runtime: &mut Runtime, ty: &TypeHandle) -> Result<Option<TypeHandle>> {
    if ty.is_builtin() {
        return Ok(None);
    }
    let definition = runtime.assembly(ty.assembly)?.type_def(ty.token)?.clone();
    let Some(base) = definition.extends else {
        return Ok(None);
    };
    let base = runtime.resolve_type(ty.assembly, base, &ty.generic_args, &[])?;
    if runtime.base_type_name(&base)? != "System.Enum" {
        return Ok(None);
    }
    let field = definition
        .fields
        .iter()
        .filter_map(|token| runtime.assembly(ty.assembly).ok()?.field(*token).ok())
        .find(|field| field.name == "value__")
        .cloned()
        .ok_or_else(|| Error::TypeLoad("enum has no value__ field".into()))?;
    let underlying = runtime.resolve_sig(ty.assembly, &field.ty, &ty.generic_args, &[])?;
    if !underlying.is_builtin() || !matches!(underlying.token, 4..=11) {
        return Err(Error::TypeLoad(
            "enum underlying type is not an integer".into(),
        ));
    }
    Ok(Some(underlying))
}

fn list_element(runtime: &Runtime, ty: &TypeHandle) -> Result<Option<TypeHandle>> {
    if ty.is_builtin() && runtime.base_type_name(ty)? == "System.Collections.Generic.List`1" {
        match ty.generic_args.as_slice() {
            [element] => return Ok(Some(element.clone())),
            _ => {
                return Err(Error::TypeLoad(
                    "List<T> requires exactly one type argument".into(),
                ))
            }
        }
    }
    Ok(None)
}

/// Capture selected guest fields without executing guest constructors/getters.
/// The result contains no heap references and can be used with another runtime
/// loaded with the same assembly schemas. Arbitrary classes and
/// `[SerializeReference]` are rejected even when their current value is null.
pub fn capture_state(
    runtime: &mut Runtime,
    object: ObjectRef,
    limits: SerializationLimits,
) -> Result<SerializedState> {
    let _root = runtime.root(object)?;
    let (ty, fields) = match runtime.heap.get(object)? {
        ObjectData::Instance { ty, fields } if !ty.is_builtin() => (ty.clone(), fields.clone()),
        _ => return Err(mismatch("state receiver must be a managed class instance")),
    };
    if runtime.is_value_type(&ty)? {
        return Err(mismatch("state receiver is a value type"));
    }
    let mut budget = Budget::new(limits)?;
    budget.node(0)?;
    let mut active = HashSet::from_iter([object]);
    Ok(SerializedState {
        ty: type_id(runtime, &ty)?,
        fields: capture_fields(runtime, &ty, &fields, &mut budget, &mut active, 1)?,
    })
}

fn capture_fields(
    runtime: &mut Runtime,
    ty: &TypeHandle,
    values: &crate::value::FieldMap,
    budget: &mut Budget,
    active: &mut HashSet<ObjectRef>,
    depth: usize,
) -> Result<Vec<SerializedField>> {
    let handles = serialized_field_handles(runtime, ty)?;
    budget.collection(handles.len())?;
    let mut fields = Vec::with_capacity(handles.len());
    for field in handles {
        let (name, field_ty) = field_schema(runtime, &field)?;
        let value = values
            .get(&field)
            .ok_or_else(|| mismatch(format!("missing field {name}")))?;
        fields.push(SerializedField {
            declaring_type: type_id(runtime, &field.owner)?,
            name,
            field_type: type_id(runtime, &field_ty)?,
            value: capture_value(runtime, &field_ty, value, budget, active, depth)?,
        });
    }
    Ok(fields)
}

fn capture_value(
    runtime: &mut Runtime,
    ty: &TypeHandle,
    value: &Value,
    budget: &mut Budget,
    active: &mut HashSet<ObjectRef>,
    depth: usize,
) -> Result<SerializedValue> {
    budget.node(depth)?;
    if ty.is_builtin() {
        let primitive = match ty.token {
            2 => Some(SerializedValue::Bool(value.as_i32()? != 0)),
            3 => Some(SerializedValue::Char(
                u16::try_from(value.as_i32()?).map_err(|_| mismatch("Char range"))?,
            )),
            4 => Some(SerializedValue::I8(
                i8::try_from(value.as_i32()?).map_err(|_| mismatch("SByte range"))?,
            )),
            5 => Some(SerializedValue::U8(
                u8::try_from(value.as_i32()?).map_err(|_| mismatch("Byte range"))?,
            )),
            6 => Some(SerializedValue::I16(
                i16::try_from(value.as_i32()?).map_err(|_| mismatch("Int16 range"))?,
            )),
            7 => Some(SerializedValue::U16(
                u16::try_from(value.as_i32()?).map_err(|_| mismatch("UInt16 range"))?,
            )),
            8 => Some(SerializedValue::I32(value.as_i32()?)),
            9 => Some(SerializedValue::U32(value.as_i32()? as u32)),
            10 => Some(SerializedValue::I64(value.as_i64()?)),
            11 => Some(SerializedValue::U64(value.as_i64()? as u64)),
            12 => Some(SerializedValue::Single(value.as_f32()?.to_bits())),
            13 => Some(SerializedValue::Double(value.as_f64()?.to_bits())),
            14 => {
                if value.is_null() {
                    Some(SerializedValue::Null)
                } else {
                    let units = match runtime.heap.get(value.as_object()?)? {
                        ObjectData::String(units) => units,
                        _ => return Err(mismatch("expected string")),
                    };
                    budget.string(units.len())?;
                    Some(SerializedValue::String(units.clone()))
                }
            }
            _ => None,
        };
        if let Some(primitive) = primitive {
            return Ok(primitive);
        }
    }
    if let Some(underlying) = enum_underlying(runtime, ty)? {
        return Ok(SerializedValue::Enum {
            ty: type_id(runtime, ty)?,
            underlying: Box::new(capture_value(
                runtime,
                &underlying,
                value,
                budget,
                active,
                depth + 1,
            )?),
        });
    }
    if let Some((element, _)) = runtime.array_types.get(ty).cloned() {
        require_vector(runtime, ty)?;
        if value.is_null() {
            return Ok(SerializedValue::Null);
        }
        let object = value.as_object()?;
        if !active.insert(object) {
            return Err(Error::Unsupported("cyclic snapshot container graph".into()));
        }
        let elements = match runtime.heap.get(object)? {
            ObjectData::Array {
                element_type,
                lengths,
                lower_bounds,
                elements,
            } if *element_type == element
                && lengths.as_slice() == [elements.len()]
                && lower_bounds.as_slice() == [0] =>
            {
                budget.collection(elements.len())?;
                elements.to_vec()
            }
            _ => return Err(mismatch("array element type/rank/lower bound")),
        };
        let result = SerializedValue::Array {
            element_type: type_id(runtime, &element)?,
            elements: elements
                .iter()
                .map(|v| capture_value(runtime, &element, &v, budget, active, depth + 1))
                .collect::<Result<Vec<_>>>()?,
        };
        active.remove(&object);
        return Ok(result);
    }
    if let Some(element) = list_element(runtime, ty)? {
        if value.is_null() {
            return Ok(SerializedValue::Null);
        }
        let object = value.as_object()?;
        if !active.insert(object) {
            return Err(Error::Unsupported("cyclic snapshot container graph".into()));
        }
        match runtime.heap.get(object)? {
            ObjectData::Instance { ty: actual, .. } if actual == ty => {}
            _ => return Err(mismatch("List<T> instance type")),
        }
        budget.collection(runtime.serialization_list_len(object)?)?;
        let elements = runtime.serialization_list_elements(object)?;
        let result = SerializedValue::List {
            element_type: type_id(runtime, &element)?,
            elements: elements
                .iter()
                .map(|v| capture_value(runtime, &element, v, budget, active, depth + 1))
                .collect::<Result<Vec<_>>>()?,
        };
        active.remove(&object);
        return Ok(result);
    }
    if !ty.is_builtin() && runtime.is_value_type(ty)? {
        match value {
            Value::Struct(data) if data.ty == *ty => {
                return Ok(SerializedValue::Struct {
                    ty: type_id(runtime, ty)?,
                    fields: capture_fields(runtime, ty, &data.fields, budget, active, depth + 1)?,
                })
            }
            _ => return Err(mismatch("struct value type")),
        }
    }
    Err(unsupported(runtime, ty))
}

/// Restore into an existing rooted class instance. Field names, declaring
/// types, scalar types and collection elements are checked before publishing
/// any changes. A failure leaves the receiver and its old reachable objects
/// unchanged. Detached temporary allocations are reclaimed by the next GC.
/// Excluded fields on the receiver and existing inline structs are preserved;
/// new collection elements start with default nonserialized struct fields.
pub fn restore_state(
    runtime: &mut Runtime,
    object: ObjectRef,
    state: &SerializedState,
    limits: SerializationLimits,
) -> Result<()> {
    let _root = runtime.root(object)?;
    let (ty, old_fields) = match runtime.heap.get(object)? {
        ObjectData::Instance { ty, fields } if !ty.is_builtin() => (ty.clone(), fields.clone()),
        _ => return Err(mismatch("state receiver must be a managed class instance")),
    };
    if runtime.is_value_type(&ty)? || type_id(runtime, &ty)? != state.ty {
        return Err(mismatch("receiver type"));
    }
    let mut budget = Budget::new(limits)?;
    budget.node(0)?;
    let mut roots = Vec::new();
    let fields = restore_fields(
        runtime,
        &ty,
        &state.fields,
        old_fields,
        &mut budget,
        &mut roots,
        1,
    )?;
    // All validation and potentially failing allocations are complete. This
    // single replacement is the publication point; old referenced containers
    // have not been modified along the way.
    runtime
        .heap
        .replace_data(object, ObjectData::Instance { ty, fields })?;
    Ok(())
}

fn restore_fields(
    runtime: &mut Runtime,
    ty: &TypeHandle,
    input: &[SerializedField],
    mut values: crate::value::FieldMap,
    budget: &mut Budget,
    roots: &mut Vec<RootedObject>,
    depth: usize,
) -> Result<crate::value::FieldMap> {
    let handles = serialized_field_handles(runtime, ty)?;
    budget.collection(input.len())?;
    if input.len() != handles.len() {
        return Err(mismatch("field count"));
    }
    // Match names/declaring identities before creating any managed values.
    let mut expected = HashMap::default();
    for handle in handles {
        let (name, field_ty) = field_schema(runtime, &handle)?;
        let key = (type_id(runtime, &handle.owner)?, name);
        if expected.insert(key, (handle, field_ty)).is_some() {
            return Err(mismatch("duplicate metadata field"));
        }
    }
    for field in input {
        let key = (field.declaring_type.clone(), field.name.clone());
        let (handle, field_ty) = expected
            .remove(&key)
            .ok_or_else(|| mismatch(format!("unknown or duplicate field {}", field.name)))?;
        if field.field_type != type_id(runtime, &field_ty)? {
            return Err(mismatch(format!("declared type of field {}", field.name)));
        }
        let value = restore_value(
            runtime,
            &field_ty,
            &field.value,
            values.get(&handle),
            budget,
            roots,
            depth,
        )?;
        values.insert(handle, value);
    }
    Ok(values)
}

fn root_allocation(
    runtime: &mut Runtime,
    data: ObjectData,
    roots: &mut Vec<RootedObject>,
) -> Result<Value> {
    let object = runtime.heap.allocate(data)?;
    roots.push(runtime.root(object)?);
    Ok(Value::Object(object))
}

fn restore_value(
    runtime: &mut Runtime,
    ty: &TypeHandle,
    input: &SerializedValue,
    previous: Option<&Value>,
    budget: &mut Budget,
    roots: &mut Vec<RootedObject>,
    depth: usize,
) -> Result<Value> {
    budget.node(depth)?;
    if ty.is_builtin() && matches!(ty.token, 2..=14) {
        return match (ty.token, input) {
            (2, SerializedValue::Bool(v)) => Ok(Value::I32(i32::from(*v))),
            (3, SerializedValue::Char(v)) => Ok(Value::I32(i32::from(*v))),
            (4, SerializedValue::I8(v)) => Ok(Value::I32(i32::from(*v))),
            (5, SerializedValue::U8(v)) => Ok(Value::I32(i32::from(*v))),
            (6, SerializedValue::I16(v)) => Ok(Value::I32(i32::from(*v))),
            (7, SerializedValue::U16(v)) => Ok(Value::I32(i32::from(*v))),
            (8, SerializedValue::I32(v)) => Ok(Value::I32(*v)),
            (9, SerializedValue::U32(v)) => Ok(Value::I32(*v as i32)),
            (10, SerializedValue::I64(v)) => Ok(Value::I64(*v)),
            (11, SerializedValue::U64(v)) => Ok(Value::I64(*v as i64)),
            (12, SerializedValue::Single(v)) => Ok(Value::F32(f32::from_bits(*v))),
            (13, SerializedValue::Double(v)) => Ok(Value::F64(f64::from_bits(*v))),
            (14, SerializedValue::Null) => Ok(Value::Null),
            (14, SerializedValue::String(units)) => {
                budget.string(units.len())?;
                root_allocation(runtime, ObjectData::String(units.clone()), roots)
            }
            _ => Err(mismatch(format!("scalar {}", runtime.type_name(ty)?))),
        };
    }
    if let Some(underlying) = enum_underlying(runtime, ty)? {
        return match input {
            SerializedValue::Enum {
                ty: saved_ty,
                underlying: value,
            } if *saved_ty == type_id(runtime, ty)? => restore_value(
                runtime,
                &underlying,
                value,
                previous,
                budget,
                roots,
                depth + 1,
            ),
            _ => Err(mismatch("enum type or representation")),
        };
    }
    if let Some((element, _)) = runtime.array_types.get(ty).cloned() {
        require_vector(runtime, ty)?;
        if matches!(input, SerializedValue::Null) {
            return Ok(Value::Null);
        }
        let elements = match input {
            SerializedValue::Array {
                element_type,
                elements,
            } if *element_type == type_id(runtime, &element)? => elements,
            _ => return Err(mismatch("array type")),
        };
        budget.collection(elements.len())?;
        let elements = elements
            .iter()
            .map(|v| restore_value(runtime, &element, v, None, budget, roots, depth + 1))
            .collect::<Result<Vec<_>>>()?;
        return root_allocation(
            runtime,
            ObjectData::Array {
                element_type: element,
                lengths: vec![elements.len()],
                lower_bounds: vec![0],
                elements: elements.into(),
            },
            roots,
        );
    }
    if let Some(element) = list_element(runtime, ty)? {
        if matches!(input, SerializedValue::Null) {
            return Ok(Value::Null);
        }
        let elements = match input {
            SerializedValue::List {
                element_type,
                elements,
            } if *element_type == type_id(runtime, &element)? => elements,
            _ => return Err(mismatch("list element type")),
        };
        budget.collection(elements.len())?;
        let elements = elements
            .iter()
            .map(|v| restore_value(runtime, &element, v, None, budget, roots, depth + 1))
            .collect::<Result<Vec<_>>>()?;
        let object = runtime.serialization_new_list(ty, elements)?;
        roots.push(runtime.root(object)?);
        return Ok(Value::Object(object));
    }
    if !ty.is_builtin() && runtime.is_value_type(ty)? {
        let fields = match input {
            SerializedValue::Struct {
                ty: saved_ty,
                fields,
            } if *saved_ty == type_id(runtime, ty)? => fields,
            _ => return Err(mismatch("struct type")),
        };
        let baseline = match previous {
            Some(Value::Struct(value)) if value.ty == *ty => value.fields.clone(),
            _ => match runtime.default_value(ty)? {
                Value::Struct(value) => value.fields,
                _ => return Err(mismatch("struct default value")),
            },
        };
        let fields = restore_fields(runtime, ty, fields, baseline, budget, roots, depth + 1)?;
        return Ok(Value::Struct(Box::new(StructValue {
            ty: ty.clone(),
            fields,
        })));
    }
    Err(unsupported(runtime, ty))
}
