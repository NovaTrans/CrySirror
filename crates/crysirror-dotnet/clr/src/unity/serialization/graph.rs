//! Owned managed object graphs. Node indices retain aliases and cycles without
//! retaining a source runtime. This format is separate from Unity asset files.
use super::*;
use crate::metadata::TypeSig;

mod migration;
pub use migration::{migrate_graph, GraphFieldMigration, GraphMigration, GraphTypeMigration};

/// A reference is an index into `SerializedGraph::nodes`, never a heap handle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GraphValue {
    Null,
    Scalar(SerializedValue),
    Reference(usize),
    Struct {
        ty: SerializedType,
        fields: Vec<GraphField>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphField {
    pub declaring_type: SerializedType,
    pub name: String,
    pub field_type: SerializedType,
    pub value: GraphValue,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GraphNode {
    Object {
        ty: SerializedType,
        fields: Vec<GraphField>,
    },
    String(Vec<u16>),
    Array {
        element_type: SerializedType,
        elements: Vec<GraphValue>,
    },
    List {
        element_type: SerializedType,
        elements: Vec<GraphValue>,
    },
    Boxed {
        ty: SerializedType,
        value: GraphValue,
    },
}

/// Version 1 stores ordinary managed classes, inline value types, boxes,
/// UTF-16 strings, vectors and List<T>. Engine/native resources, delegates,
/// finalizable classes and other intrinsic containers are rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SerializedGraph {
    pub format_version: u32,
    pub root: usize,
    pub nodes: Vec<GraphNode>,
}

fn graph_schema(runtime: &mut Runtime, field: &FieldHandle) -> Result<(String, TypeHandle)> {
    let definition = runtime
        .assembly(field.assembly)?
        .field(field.token)?
        .clone();
    let ty = runtime.resolve_sig(
        field.assembly,
        &definition.ty,
        &field.owner.generic_args,
        &[],
    )?;
    Ok((definition.name, ty))
}

fn permitted_type(runtime: &mut Runtime, ty: &TypeHandle, depth: usize) -> Result<()> {
    if depth > 128 {
        return Err(mismatch("graph type nesting"));
    }
    if let Some((element, _)) = runtime.array_types.get(ty).cloned() {
        require_vector(runtime, ty)?;
        return permitted_type(runtime, &element, depth + 1);
    }
    if let Some(element) = list_element(runtime, ty)? {
        return permitted_type(runtime, &element, depth + 1);
    }
    if ty.is_builtin() {
        if (2..=14).contains(&ty.token)
            || matches!(
                runtime.base_type_name(ty)?.as_str(),
                "System.Object" | "System.Array"
            )
        {
            return Ok(());
        }
        return Err(unsupported(runtime, ty));
    }
    runtime.validate_runtime_instantiation(ty)?;
    if runtime.generic_type_is_byref_like(ty)? {
        return Err(unsupported(runtime, ty));
    }
    // Type arguments are resolved independently when restoring an identity.
    // Apply the same admission policy during capture, even when no selected
    // field uses an argument (for example an empty Wrapper<IntPtr>).
    for argument in &ty.generic_args {
        permitted_type(runtime, argument, depth + 1)?;
    }
    // User classes inheriting engine or intrinsic resource types cannot bypass
    // the resource boundary by hiding their non-public base fields.
    let mut current = Some(ty.clone());
    let mut seen = HashSet::default();
    while let Some(owner) = current {
        if seen.len() >= 128 || !seen.insert(owner.clone()) {
            return Err(mismatch("graph inheritance cycle"));
        }
        let name = runtime.base_type_name(&owner)?;
        if name == "UnityEngine.Object"
            || name == "UnityEngine.Component"
            || name == "UnityEngine.GameObject"
        {
            return Err(unsupported(runtime, ty));
        }
        if owner.is_builtin() {
            return if matches!(
                name.as_str(),
                "System.Object" | "System.ValueType" | "System.Enum"
            ) {
                Ok(())
            } else {
                Err(unsupported(runtime, ty))
            };
        }
        let base = runtime
            .assembly(owner.assembly)?
            .type_def(owner.token)?
            .extends;
        current = base
            .map(|token| runtime.resolve_type(owner.assembly, token, &owner.generic_args, &[]))
            .transpose()?;
    }
    Ok(())
}

fn concrete_object(runtime: &mut Runtime, ty: &TypeHandle) -> Result<()> {
    permitted_type(runtime, ty, 0)?;
    if ty.is_builtin()
        || runtime.is_value_type(ty)?
        || runtime.assembly(ty.assembly)?.type_def(ty.token)?.flags & (0x20 | 0x80) != 0
    {
        return Err(mismatch("graph object must be a concrete managed class"));
    }
    if runtime.finalizer_method(ty)?.is_some() {
        return Err(Error::Unsupported(
            "graph snapshots do not create or retain finalizable classes".into(),
        ));
    }
    Ok(())
}

fn scalar_type(runtime: &mut Runtime, ty: &TypeHandle) -> Result<bool> {
    Ok(ty.is_builtin() && (2..=13).contains(&ty.token) || enum_underlying(runtime, ty)?.is_some())
}

struct Capture {
    budget: Budget,
    objects: Vec<(ObjectRef, usize)>,
    identities: HashMap<ObjectRef, usize>,
}
impl Capture {
    fn reference(&mut self, object: ObjectRef, depth: usize) -> Result<GraphValue> {
        if let Some(index) = self.identities.get(&object) {
            return Ok(GraphValue::Reference(*index));
        }
        self.budget.node(depth)?;
        let index = self.objects.len();
        self.objects.push((object, depth));
        self.identities.insert(object, index);
        Ok(GraphValue::Reference(index))
    }

    fn fields(
        &mut self,
        runtime: &mut Runtime,
        ty: &TypeHandle,
        values: &crate::value::FieldMap,
        depth: usize,
    ) -> Result<Vec<GraphField>> {
        let handles = serialized_field_handles(runtime, ty)?;
        self.budget.collection(handles.len())?;
        let mut fields = Vec::with_capacity(handles.len());
        for handle in handles {
            let (name, field_ty) = graph_schema(runtime, &handle)?;
            let value = values
                .get(&handle)
                .ok_or_else(|| mismatch(format!("missing field {name}")))?;
            fields.push(GraphField {
                declaring_type: type_id(runtime, &handle.owner)?,
                name,
                field_type: type_id(runtime, &field_ty)?,
                value: self.value(runtime, &field_ty, value, depth)?,
            });
        }
        Ok(fields)
    }

    fn value(
        &mut self,
        runtime: &mut Runtime,
        ty: &TypeHandle,
        value: &Value,
        depth: usize,
    ) -> Result<GraphValue> {
        permitted_type(runtime, ty, 0)?;
        self.budget.node(depth)?;
        if scalar_type(runtime, ty)? {
            return Ok(GraphValue::Scalar(capture_value(
                runtime,
                ty,
                value,
                &mut self.budget,
                &mut HashSet::default(),
                depth,
            )?));
        }
        if runtime.is_value_type(ty)? {
            return match value {
                Value::Struct(record) if &record.ty == ty => Ok(GraphValue::Struct {
                    ty: type_id(runtime, ty)?,
                    fields: self.fields(runtime, ty, &record.fields, depth + 1)?,
                }),
                _ => Err(mismatch("graph inline struct type")),
            };
        }
        if value.is_null() {
            return Ok(GraphValue::Null);
        }
        if !runtime.assignable(value, ty)? {
            return Err(mismatch("graph reference type"));
        }
        self.reference(value.as_object()?, depth)
    }

    fn object(
        &mut self,
        runtime: &mut Runtime,
        object: ObjectRef,
        depth: usize,
    ) -> Result<GraphNode> {
        // Check lengths before cloning resident containers into the host snapshot.
        match runtime.heap.get(object)? {
            ObjectData::String(units) => self.budget.string(units.len())?,
            ObjectData::Array { elements, .. } => self.budget.collection(elements.len())?,
            ObjectData::Instance { fields, .. } => self.budget.collection(fields.len())?,
            ObjectData::Boxed { .. } => {}
            _ => {
                return Err(Error::Unsupported(
                    "graph contains a delegate, reflection object or exception resource".into(),
                ))
            }
        }
        let data = runtime.heap.get(object)?.clone();
        match data {
            ObjectData::String(units) => Ok(GraphNode::String(units)),
            ObjectData::Array {
                element_type,
                lengths,
                lower_bounds,
                elements,
            } => {
                if lengths.as_slice() != [elements.len()] || lower_bounds.as_slice() != [0] {
                    return Err(Error::Unsupported(
                        "graph arrays require zero-based vectors".into(),
                    ));
                }
                let ty = runtime.value_type(&Value::Object(object))?;
                require_vector(runtime, &ty)?;
                permitted_type(runtime, &element_type, 0)?;
                let mut values = Vec::with_capacity(elements.len());
                for value in elements.iter() {
                    values.push(self.value(runtime, &element_type, &value, depth + 1)?);
                }
                Ok(GraphNode::Array {
                    element_type: type_id(runtime, &element_type)?,
                    elements: values,
                })
            }
            ObjectData::Instance { ty, fields } => {
                if let Some(element) = list_element(runtime, &ty)? {
                    self.budget
                        .collection(runtime.serialization_list_len(object)?)?;
                    let elements = runtime.serialization_list_elements(object)?;
                    let mut values = Vec::with_capacity(elements.len());
                    for value in &elements {
                        values.push(self.value(runtime, &element, value, depth + 1)?);
                    }
                    Ok(GraphNode::List {
                        element_type: type_id(runtime, &element)?,
                        elements: values,
                    })
                } else {
                    concrete_object(runtime, &ty)?;
                    Ok(GraphNode::Object {
                        ty: type_id(runtime, &ty)?,
                        fields: self.fields(runtime, &ty, &fields, depth + 1)?,
                    })
                }
            }
            ObjectData::Boxed { ty, value } => {
                if !runtime.is_value_type(&ty)? {
                    return Err(mismatch("graph box contains a reference type"));
                }
                Ok(GraphNode::Boxed {
                    ty: type_id(runtime, &ty)?,
                    value: self.value(runtime, &ty, &value, depth + 1)?,
                })
            }
            _ => unreachable!(),
        }
    }
}

/// Capture a managed object graph without constructors, getters or callbacks.
/// `[SerializeReference]`, cycles, polymorphism, shared strings, arrays, lists
/// and boxes retain their identity. The old by-value capture API is unchanged.
pub fn capture_graph(
    runtime: &mut Runtime,
    object: ObjectRef,
    limits: SerializationLimits,
) -> Result<SerializedGraph> {
    let _root = runtime.root(object)?;
    let ty = runtime.value_type(&Value::Object(object))?;
    concrete_object(runtime, &ty)?;
    let mut capture = Capture {
        budget: Budget::new(limits)?,
        objects: Vec::new(),
        identities: HashMap::default(),
    };
    capture.reference(object, 0)?;
    let mut nodes = Vec::new();
    let mut index = 0;
    while index < capture.objects.len() {
        let (object, depth) = capture.objects[index];
        nodes.push(capture.object(runtime, object, depth)?);
        index += 1;
    }
    let state = SerializedGraph {
        format_version: 1,
        root: 0,
        nodes,
    };
    validate_graph(&state, limits)?;
    Ok(state)
}

fn check_type(input: &SerializedType, budget: &mut Budget, depth: usize) -> Result<()> {
    budget.node(depth)?;
    budget.string(input.name.encode_utf16().count())?;
    budget.string(input.assembly.encode_utf16().count())?;
    budget.string(input.culture.encode_utf16().count())?;
    budget.collection(input.generic_arguments.len())?;
    for argument in &input.generic_arguments {
        check_type(argument, budget, depth + 1)?;
    }
    Ok(())
}

fn check_scalar(input: &SerializedValue, budget: &mut Budget, depth: usize) -> Result<()> {
    budget.node(depth)?;
    match input {
        SerializedValue::Bool(_)
        | SerializedValue::Char(_)
        | SerializedValue::I8(_)
        | SerializedValue::U8(_)
        | SerializedValue::I16(_)
        | SerializedValue::U16(_)
        | SerializedValue::I32(_)
        | SerializedValue::U32(_)
        | SerializedValue::I64(_)
        | SerializedValue::U64(_)
        | SerializedValue::Single(_)
        | SerializedValue::Double(_) => Ok(()),
        SerializedValue::Enum { ty, underlying } => {
            check_type(ty, budget, depth + 1)?;
            if !matches!(
                **underlying,
                SerializedValue::I8(_)
                    | SerializedValue::U8(_)
                    | SerializedValue::I16(_)
                    | SerializedValue::U16(_)
                    | SerializedValue::I32(_)
                    | SerializedValue::U32(_)
                    | SerializedValue::I64(_)
                    | SerializedValue::U64(_)
            ) {
                return Err(mismatch("graph enum must have an integer scalar"));
            }
            check_scalar(underlying, budget, depth + 1)
        }
        _ => Err(mismatch("graph scalar contains a container or null")),
    }
}

fn check_fields(
    fields: &[GraphField],
    budget: &mut Budget,
    depth: usize,
    references: &mut Vec<usize>,
) -> Result<()> {
    budget.collection(fields.len())?;
    let mut keys = HashSet::default();
    for field in fields {
        check_type(&field.declaring_type, budget, depth + 1)?;
        check_type(&field.field_type, budget, depth + 1)?;
        budget.string(field.name.encode_utf16().count())?;
        if !keys.insert((&field.declaring_type, &field.name)) {
            return Err(mismatch("duplicate graph field"));
        }
        check_value(&field.value, budget, depth, references)?;
    }
    Ok(())
}

fn check_value(
    value: &GraphValue,
    budget: &mut Budget,
    depth: usize,
    references: &mut Vec<usize>,
) -> Result<()> {
    budget.node(depth)?;
    match value {
        GraphValue::Null => Ok(()),
        GraphValue::Reference(index) => {
            references.push(*index);
            Ok(())
        }
        GraphValue::Scalar(value) => check_scalar(value, budget, depth + 1),
        GraphValue::Struct { ty, fields } => {
            check_type(ty, budget, depth + 1)?;
            check_fields(fields, budget, depth + 1, references)
        }
    }
}

/// Validate owned data before recursion, cloning, type resolution or allocation.
/// Graph depth is shortest distance from the root; inline/type depth is bounded
/// separately by the same limit. Every listed node must be reachable.
fn validate_graph(state: &SerializedGraph, limits: SerializationLimits) -> Result<Vec<Vec<usize>>> {
    let mut budget = Budget::new(limits)?;
    if state.format_version != 1
        || state.root >= state.nodes.len()
        || !matches!(state.nodes[state.root], GraphNode::Object { .. })
    {
        return Err(mismatch("graph version or root"));
    }
    budget.collection(state.nodes.len())?;
    let mut edges = Vec::with_capacity(state.nodes.len());
    for node in &state.nodes {
        budget.node(0)?;
        let mut references = Vec::new();
        match node {
            GraphNode::Object { ty, fields } => {
                check_type(ty, &mut budget, 0)?;
                check_fields(fields, &mut budget, 1, &mut references)?;
            }
            GraphNode::String(units) => budget.string(units.len())?,
            GraphNode::Array {
                element_type,
                elements,
            }
            | GraphNode::List {
                element_type,
                elements,
            } => {
                check_type(element_type, &mut budget, 0)?;
                budget.collection(elements.len())?;
                for value in elements {
                    check_value(value, &mut budget, 1, &mut references)?;
                }
            }
            GraphNode::Boxed { ty, value } => {
                check_type(ty, &mut budget, 0)?;
                check_value(value, &mut budget, 1, &mut references)?;
            }
        }
        if references.iter().any(|index| *index >= state.nodes.len()) {
            return Err(mismatch("graph reference outside node table"));
        }
        edges.push(references);
    }
    let mut visited = vec![false; edges.len()];
    let mut queue = std::collections::VecDeque::from([(state.root, 0usize)]);
    visited[state.root] = true;
    while let Some((index, depth)) = queue.pop_front() {
        if depth > limits.max_depth {
            return Err(Error::ResourceLimit(
                "graph reference depth exceeded".into(),
            ));
        }
        for next in &edges[index] {
            if !visited[*next] {
                visited[*next] = true;
                queue.push_back((*next, depth + 1));
            }
        }
    }
    if visited.iter().any(|value| !value) {
        return Err(mismatch("graph has unreachable nodes"));
    }
    Ok(edges)
}

fn resolve_id(runtime: &mut Runtime, input: &SerializedType) -> Result<TypeHandle> {
    let arguments = input
        .generic_arguments
        .iter()
        .map(|ty| resolve_id(runtime, ty))
        .collect::<Result<Vec<_>>>()?;
    let ty = if input.assembly == "<array>" {
        if input.name != "rank1" || arguments.len() != 1 {
            return Err(mismatch("graph array identity"));
        }
        runtime.resolve_sig(
            usize::MAX,
            &TypeSig::SzArray(Box::new(TypeSig::MVar(0))),
            &[],
            &arguments,
        )?
    } else if input.assembly == "<intrinsic>" {
        let mut ty = runtime.builtin_type(&input.name);
        ty.generic_args = (arguments).into();
        ty
    } else {
        let mut matched = None;
        for (index, assembly) in runtime.assemblies.iter().enumerate() {
            let identity = assembly.identity()?;
            if identity.name == input.assembly
                && identity.version == input.version
                && identity.culture == input.culture
                && identity.public_key_token == input.public_key_token
                && identity.content_type == input.content_type
            {
                if matched.replace(index).is_some() {
                    return Err(mismatch("ambiguous graph assembly identity"));
                }
            }
        }
        let assembly = matched.ok_or_else(|| {
            mismatch(format!(
                "graph assembly {} version {:?} is not loaded",
                input.assembly, input.version
            ))
        })?;
        let mut ty = runtime.find_type(assembly, &input.name)?;
        ty.generic_args = (arguments).into();
        ty
    };
    if type_id(runtime, &ty)? != *input {
        return Err(mismatch("graph full type identity"));
    }
    permitted_type(runtime, &ty, 0)?;
    Ok(ty)
}

fn node_type(runtime: &mut Runtime, node: &GraphNode) -> Result<TypeHandle> {
    match node {
        GraphNode::Object { ty, .. } => {
            let ty = resolve_id(runtime, ty)?;
            concrete_object(runtime, &ty)?;
            Ok(ty)
        }
        GraphNode::Boxed { ty, .. } => {
            let ty = resolve_id(runtime, ty)?;
            if !runtime.is_value_type(&ty)? {
                return Err(mismatch("graph box type"));
            }
            Ok(ty)
        }
        GraphNode::String(_) => Ok(TypeHandle::builtin(14)),
        GraphNode::Array { element_type, .. } => {
            let element = resolve_id(runtime, element_type)?;
            runtime.resolve_sig(
                usize::MAX,
                &TypeSig::SzArray(Box::new(TypeSig::MVar(0))),
                &[],
                &[element],
            )
        }
        GraphNode::List { element_type, .. } => {
            let element = resolve_id(runtime, element_type)?;
            let mut ty = runtime.builtin_type("System.Collections.Generic.List`1");
            ty.generic_args.push(element);
            runtime.validate_runtime_instantiation(&ty)?;
            Ok(ty)
        }
    }
}

struct Restore<'a> {
    objects: &'a [ObjectRef],
    types: &'a [TypeHandle],
    limits: SerializationLimits,
}
impl Restore<'_> {
    fn value(&self, runtime: &mut Runtime, ty: &TypeHandle, input: &GraphValue) -> Result<Value> {
        permitted_type(runtime, ty, 0)?;
        match input {
            GraphValue::Null if !runtime.is_value_type(ty)? => Ok(Value::Null),
            GraphValue::Reference(index) if !runtime.is_value_type(ty)? => {
                if !runtime.type_assignable(&self.types[*index], ty)? {
                    return Err(mismatch("graph referenced node type"));
                }
                Ok(Value::Object(self.objects[*index]))
            }
            GraphValue::Scalar(value) if scalar_type(runtime, ty)? => restore_value(
                runtime,
                ty,
                value,
                None,
                &mut Budget::new(self.limits)?,
                &mut Vec::new(),
                0,
            ),
            GraphValue::Struct {
                ty: identity,
                fields,
            } if runtime.is_value_type(ty)? && type_id(runtime, ty)? == *identity => {
                let Value::Struct(record) = runtime.default_value(ty)? else {
                    return Err(mismatch("graph inline struct schema"));
                };
                let values = self.fields(runtime, ty, fields, record.fields)?;
                Ok(Value::Struct(Box::new(StructValue {
                    ty: ty.clone(),
                    fields: values,
                })))
            }
            _ => Err(mismatch("graph value kind")),
        }
    }
    fn fields(
        &self,
        runtime: &mut Runtime,
        ty: &TypeHandle,
        input: &[GraphField],
        mut values: crate::value::FieldMap,
    ) -> Result<crate::value::FieldMap> {
        let handles = serialized_field_handles(runtime, ty)?;
        if input.len() != handles.len() {
            return Err(mismatch("graph field count"));
        }
        let mut expected = HashMap::default();
        for handle in handles {
            let (name, field_ty) = graph_schema(runtime, &handle)?;
            if expected
                .insert((type_id(runtime, &handle.owner)?, name), (handle, field_ty))
                .is_some()
            {
                return Err(mismatch("duplicate graph metadata field"));
            }
        }
        for field in input {
            let (handle, field_ty) = expected
                .remove(&(field.declaring_type.clone(), field.name.clone()))
                .ok_or_else(|| {
                    mismatch(format!("unknown or duplicate graph field {}", field.name))
                })?;
            if type_id(runtime, &field_ty)? != field.field_type {
                return Err(mismatch(format!(
                    "graph field {} declared type",
                    field.name
                )));
            }
            values.insert(handle, self.value(runtime, &field_ty, &field.value)?);
        }
        Ok(values)
    }
}

/// Restore into an existing root object. Validation/allocation and all new
/// objects are staged before replacing that root's fields once. On failure the
/// old root and its reachable containers remain unchanged; unreachable staged
/// allocations and type-resolution caches can remain until the next GC.
pub fn restore_graph(
    runtime: &mut Runtime,
    object: ObjectRef,
    state: &SerializedGraph,
    limits: SerializationLimits,
) -> Result<()> {
    validate_graph(state, limits)?;
    let _root = runtime.root(object)?;
    let actual = runtime.value_type(&Value::Object(object))?;
    concrete_object(runtime, &actual)?;
    let types = state
        .nodes
        .iter()
        .map(|node| node_type(runtime, node))
        .collect::<Result<Vec<_>>>()?;
    if types[state.root] != actual {
        return Err(mismatch("graph receiver type"));
    }
    let mut objects = Vec::with_capacity(state.nodes.len());
    let mut roots = Vec::with_capacity(state.nodes.len());
    // Every placeholder is private except the supplied root; no constructors or
    // finalizers are registered for these admitted object categories.
    for (index, node) in state.nodes.iter().enumerate() {
        let allocated = if index == state.root {
            object
        } else {
            match node {
                GraphNode::Object { .. } => runtime.new_object(&types[index])?,
                GraphNode::String(units) => {
                    runtime.heap.check_string_allocation(units.len())?;
                    runtime.heap.allocate(ObjectData::String(units.clone()))?
                }
                GraphNode::Array { .. } => {
                    let element_type = runtime.array_types[&types[index]].0.clone();
                    runtime.heap.allocate(ObjectData::Array {
                        element_type,
                        lengths: vec![0],
                        lower_bounds: vec![0],
                        elements: Vec::new().into(),
                    })?
                }
                GraphNode::List { .. } => runtime.heap.allocate(ObjectData::Instance {
                    ty: types[index].clone(),
                    fields: crate::value::FieldMap::new(),
                })?,
                GraphNode::Boxed { .. } => {
                    let value = runtime.default_value(&types[index])?;
                    runtime.heap.allocate(ObjectData::Boxed {
                        ty: types[index].clone(),
                        value,
                    })?
                }
            }
        };
        roots.push(runtime.root(allocated)?);
        objects.push(allocated);
    }
    let restore = Restore {
        objects: &objects,
        types: &types,
        limits,
    };
    let mut root_data = None;
    for (index, node) in state.nodes.iter().enumerate() {
        let ty = &types[index];
        let data = match node {
            GraphNode::Object { fields, .. } => {
                let ObjectData::Instance { fields: old, .. } = runtime.heap.get(objects[index])?
                else {
                    return Err(mismatch("graph placeholder type"));
                };
                let fields = restore.fields(runtime, ty, fields, old.clone())?;
                ObjectData::Instance {
                    ty: ty.clone(),
                    fields,
                }
            }
            GraphNode::String(_) => continue,
            GraphNode::Array { elements, .. } => {
                let element = runtime.array_types[ty].0.clone();
                let zero = runtime.default_value(&element)?;
                runtime.heap.check_array_replacement_for_type(
                    objects[index],
                    &element,
                    elements.len(),
                    1,
                    &zero,
                )?;
                let values = elements
                    .iter()
                    .map(|value| restore.value(runtime, &element, value))
                    .collect::<Result<Vec<_>>>()?;
                ObjectData::Array {
                    element_type: element,
                    lengths: vec![values.len()],
                    lower_bounds: vec![0],
                    elements: values.into(),
                }
            }
            GraphNode::List { elements, .. } => {
                let zero = runtime.default_value(&ty.generic_args[0])?;
                runtime.heap.check_array_allocation_for_type(
                    &ty.generic_args[0],
                    elements.len(),
                    1,
                    &zero,
                )?;
                let values = elements
                    .iter()
                    .map(|value| restore.value(runtime, &ty.generic_args[0], value))
                    .collect::<Result<Vec<_>>>()?;
                let (data, root) = runtime.serialization_list_payload(ty, values)?;
                roots.push(root);
                data
            }
            GraphNode::Boxed { value, .. } => ObjectData::Boxed {
                ty: ty.clone(),
                value: restore.value(runtime, ty, value)?,
            },
        };
        if index == state.root {
            root_data = Some(data);
        } else {
            runtime.heap.replace_data(objects[index], data)?;
        }
    }
    runtime.heap.replace_data(
        object,
        root_data.ok_or_else(|| mismatch("graph root payload"))?,
    )?;
    Ok(())
}
