use super::*;

/// An exact, one-step identity substitution. No assembly redirects or guessing
/// by short name occur; version, culture, signing identity and generic arguments
/// participate in matching.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphTypeMigration {
    pub from: SerializedType,
    pub to: SerializedType,
}

/// Field edits use source declaring/record identities and run before type maps.
/// Added values must use existing graph node indices or inline/scalar values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GraphFieldMigration {
    Rename {
        declaring_type: SerializedType,
        from: String,
        to: String,
    },
    Remove {
        declaring_type: SerializedType,
        name: String,
    },
    Add {
        record_type: SerializedType,
        field: GraphField,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GraphMigration {
    pub types: Vec<GraphTypeMigration>,
    pub fields: Vec<GraphFieldMigration>,
}

struct Transform<'a> {
    plan: &'a GraphMigration,
    types_used: Vec<bool>,
    fields_used: Vec<bool>,
    type_rules: HashMap<&'a SerializedType, usize>,
    field_edits: HashMap<(&'a SerializedType, &'a str), usize>,
    additions: HashMap<&'a SerializedType, Vec<usize>>,
    budget: Budget,
}
impl Transform<'_> {
    fn ty(&mut self, input: &SerializedType, depth: usize) -> Result<SerializedType> {
        if let Some(&index) = self.type_rules.get(input) {
            let target = &self.plan.types[index].to;
            check_type(target, &mut self.budget, depth)?;
            self.types_used[index] = true;
            Ok(target.clone())
        } else {
            self.budget.node(depth)?;
            self.budget.string(input.name.encode_utf16().count())?;
            self.budget.string(input.assembly.encode_utf16().count())?;
            self.budget.string(input.culture.encode_utf16().count())?;
            self.budget.collection(input.generic_arguments.len())?;
            let generic_arguments = input
                .generic_arguments
                .iter()
                .map(|argument| self.ty(argument, depth + 1))
                .collect::<Result<Vec<_>>>()?;
            Ok(SerializedType {
                assembly: input.assembly.clone(),
                version: input.version,
                culture: input.culture.clone(),
                public_key_token: input.public_key_token,
                content_type: input.content_type,
                name: input.name.clone(),
                generic_arguments,
            })
        }
    }
    fn scalar(&mut self, value: &SerializedValue, depth: usize) -> Result<SerializedValue> {
        self.budget.node(depth)?;
        if let SerializedValue::Enum { ty, underlying } = value {
            Ok(SerializedValue::Enum {
                ty: self.ty(ty, depth + 1)?,
                underlying: Box::new(self.scalar(underlying, depth + 1)?),
            })
        } else {
            // Source and plan validation permit only fixed-width scalars here.
            Ok(value.clone())
        }
    }
    fn value(&mut self, value: &GraphValue, depth: usize, edit_fields: bool) -> Result<GraphValue> {
        self.budget.node(depth)?;
        Ok(match value {
            GraphValue::Null => GraphValue::Null,
            GraphValue::Reference(index) => GraphValue::Reference(*index),
            GraphValue::Scalar(value) => GraphValue::Scalar(self.scalar(value, depth + 1)?),
            GraphValue::Struct { ty, fields } => GraphValue::Struct {
                ty: self.ty(ty, depth + 1)?,
                fields: self.fields(ty, fields, depth + 1, edit_fields)?,
            },
        })
    }
    fn field(
        &mut self,
        field: &GraphField,
        name: &str,
        depth: usize,
        edit_fields: bool,
    ) -> Result<GraphField> {
        let declaring_type = self.ty(&field.declaring_type, depth + 1)?;
        let field_type = self.ty(&field.field_type, depth + 1)?;
        self.budget.string(name.encode_utf16().count())?;
        Ok(GraphField {
            declaring_type,
            name: name.to_owned(),
            field_type,
            value: self.value(&field.value, depth, edit_fields)?,
        })
    }
    fn fields(
        &mut self,
        record_type: &SerializedType,
        fields: &[GraphField],
        depth: usize,
        edit_fields: bool,
    ) -> Result<Vec<GraphField>> {
        let plan = self.plan;
        let addition_count = if edit_fields {
            self.additions.get(record_type).map_or(0, Vec::len)
        } else {
            0
        };
        let retained = fields
            .iter()
            .filter(|field| {
                !edit_fields
                    || !self
                        .field_edits
                        .get(&(&field.declaring_type, field.name.as_str()))
                        .is_some_and(|index| {
                            matches!(plan.fields[*index], GraphFieldMigration::Remove { .. })
                        })
            })
            .count();
        let count = retained
            .checked_add(addition_count)
            .ok_or_else(|| Error::ResourceLimit("migration field count overflow".into()))?;
        self.budget.collection(count)?;
        let mut output = Vec::new();
        output
            .try_reserve_exact(count)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        for field in fields {
            let edit = if edit_fields {
                self.field_edits
                    .get(&(&field.declaring_type, field.name.as_str()))
                    .copied()
            } else {
                None
            };
            let name = if let Some(index) = edit {
                self.fields_used[index] = true;
                match &plan.fields[index] {
                    GraphFieldMigration::Rename { to, .. } => to.as_str(),
                    GraphFieldMigration::Remove { .. } => continue,
                    GraphFieldMigration::Add { .. } => unreachable!(),
                }
            } else {
                field.name.as_str()
            };
            output.push(self.field(field, name, depth, edit_fields)?);
        }
        for offset in 0..addition_count {
            let index = self.additions[record_type][offset];
            let GraphFieldMigration::Add { field, .. } = &plan.fields[index] else {
                unreachable!()
            };
            self.fields_used[index] = true;
            // An added payload is caller-supplied target data. Map identities,
            // but never reapply source field edits inside it. In particular,
            // Add<T>(inline T) must not expand itself recursively.
            output.push(self.field(field, &field.name, depth, false)?);
        }
        Ok(output)
    }
    fn node(&mut self, node: &GraphNode) -> Result<GraphNode> {
        self.budget.node(0)?;
        Ok(match node {
            GraphNode::Object { ty, fields } => GraphNode::Object {
                ty: self.ty(ty, 0)?,
                fields: self.fields(ty, fields, 1, true)?,
            },
            GraphNode::Array {
                element_type,
                elements,
            }
            | GraphNode::List {
                element_type,
                elements,
            } => {
                let element_type = self.ty(element_type, 0)?;
                self.budget.collection(elements.len())?;
                let elements = elements
                    .iter()
                    .map(|value| self.value(value, 1, true))
                    .collect::<Result<Vec<_>>>()?;
                if matches!(node, GraphNode::Array { .. }) {
                    GraphNode::Array {
                        element_type,
                        elements,
                    }
                } else {
                    GraphNode::List {
                        element_type,
                        elements,
                    }
                }
            }
            GraphNode::Boxed { ty, value } => GraphNode::Boxed {
                ty: self.ty(ty, 0)?,
                value: self.value(value, 1, true)?,
            },
            GraphNode::String(units) => {
                self.budget.string(units.len())?;
                GraphNode::String(units.clone())
            }
        })
    }
}

fn visit_value(value: &mut GraphValue, visitor: &mut impl FnMut(&mut usize)) {
    match value {
        GraphValue::Reference(index) => visitor(index),
        GraphValue::Struct { fields, .. } => {
            for field in fields {
                visit_value(&mut field.value, visitor);
            }
        }
        _ => {}
    }
}
fn visit_node(node: &mut GraphNode, visitor: &mut impl FnMut(&mut usize)) {
    match node {
        GraphNode::Object { fields, .. } => {
            for field in fields {
                visit_value(&mut field.value, visitor);
            }
        }
        GraphNode::Array { elements, .. } | GraphNode::List { elements, .. } => {
            for value in elements {
                visit_value(value, visitor);
            }
        }
        GraphNode::Boxed { value, .. } => visit_value(value, visitor),
        GraphNode::String(_) => {}
    }
}

fn compact(mut state: SerializedGraph) -> Result<SerializedGraph> {
    let count = state.nodes.len();
    let mut map = vec![None; count];
    let mut order = vec![state.root];
    map[state.root] = Some(0);
    let mut index = 0;
    while index < order.len() {
        let mut invalid = false;
        visit_node(&mut state.nodes[order[index]], &mut |reference| {
            if *reference >= count {
                invalid = true;
                return;
            }
            if map[*reference].is_none() {
                map[*reference] = Some(order.len());
                order.push(*reference);
            }
        });
        if invalid {
            return Err(mismatch("migration reference outside node table"));
        }
        index += 1;
    }
    let mut old = state.nodes.into_iter().map(Some).collect::<Vec<_>>();
    let mut nodes = Vec::with_capacity(order.len());
    for index in order {
        let mut node = old[index]
            .take()
            .expect("each reachable node is visited once");
        visit_node(&mut node, &mut |reference| {
            *reference = map[*reference].expect("reachable edge")
        });
        nodes.push(node);
    }
    Ok(SerializedGraph {
        format_version: 1,
        root: 0,
        nodes,
    })
}

/// Produce a separately owned migrated graph. Every rule must match; duplicate
/// or conflicting source edits fail. Removing a field prunes orphan nodes while
/// preserving aliases among retained nodes. Target schema compatibility remains
/// the responsibility of `restore_graph`, which checks real loaded metadata.
pub fn migrate_graph(
    source: &SerializedGraph,
    plan: &GraphMigration,
    limits: SerializationLimits,
) -> Result<SerializedGraph> {
    validate_graph(source, limits)?;
    let mut budget = Budget::new(limits)?;
    budget.collection(plan.types.len())?;
    budget.collection(plan.fields.len())?;
    let mut identities = HashSet::default();
    for rule in &plan.types {
        check_type(&rule.from, &mut budget, 0)?;
        check_type(&rule.to, &mut budget, 0)?;
        if rule.from == rule.to || !identities.insert(&rule.from) {
            return Err(mismatch("duplicate or redundant migration type map"));
        }
    }
    let mut edited = HashSet::default();
    for rule in &plan.fields {
        match rule {
            GraphFieldMigration::Rename {
                declaring_type,
                from,
                to,
            } => {
                check_type(declaring_type, &mut budget, 0)?;
                budget.string(from.encode_utf16().count())?;
                budget.string(to.encode_utf16().count())?;
                if from == to
                    || from.is_empty()
                    || to.is_empty()
                    || !edited.insert((declaring_type, from))
                {
                    return Err(mismatch("duplicate or redundant migration field edit"));
                }
            }
            GraphFieldMigration::Remove {
                declaring_type,
                name,
            } => {
                check_type(declaring_type, &mut budget, 0)?;
                budget.string(name.encode_utf16().count())?;
                if !edited.insert((declaring_type, name)) {
                    return Err(mismatch("conflicting migration field edit"));
                }
            }
            GraphFieldMigration::Add { record_type, field } => {
                check_type(record_type, &mut budget, 0)?;
                let mut references = Vec::new();
                check_fields(std::slice::from_ref(field), &mut budget, 0, &mut references)?;
                if references.iter().any(|index| *index >= source.nodes.len()) {
                    return Err(mismatch("migration added reference outside node table"));
                }
            }
        }
    }
    let mut transform = Transform {
        plan,
        types_used: vec![false; plan.types.len()],
        fields_used: vec![false; plan.fields.len()],
        type_rules: plan
            .types
            .iter()
            .enumerate()
            .map(|(index, rule)| (&rule.from, index))
            .collect(),
        field_edits: HashMap::default(),
        additions: HashMap::default(),
        budget: Budget::new(limits)?,
    };
    for (index, rule) in plan.fields.iter().enumerate() {
        match rule {
            GraphFieldMigration::Rename {
                declaring_type,
                from,
                ..
            } => {
                transform
                    .field_edits
                    .insert((declaring_type, from.as_str()), index);
            }
            GraphFieldMigration::Remove {
                declaring_type,
                name,
            } => {
                transform
                    .field_edits
                    .insert((declaring_type, name.as_str()), index);
            }
            GraphFieldMigration::Add { record_type, .. } => {
                transform
                    .additions
                    .entry(record_type)
                    .or_default()
                    .push(index);
            }
        }
    }
    // Charge the transformed intermediate graph before each owned copy. Source
    // and plan can fit independently while their combined expansion does not.
    transform.budget.collection(source.nodes.len())?;
    let nodes = source
        .nodes
        .iter()
        .map(|node| transform.node(node))
        .collect::<Result<Vec<_>>>()?;
    let state = SerializedGraph {
        format_version: source.format_version,
        root: source.root,
        nodes,
    };
    if transform.types_used.iter().any(|used| !used)
        || transform.fields_used.iter().any(|used| !used)
    {
        return Err(mismatch("migration contains an unmatched rule"));
    }
    let state = compact(state)?;
    validate_graph(&state, limits)?;
    Ok(state)
}
