//! Generic parameter identities, substitution and bounded constraint checking.
//! Intrinsic type metadata comes from an independently recorded CoreCLR 8 image.
use super::*;

mod intrinsic_parameters;
mod supplemental_profiles;
mod expression_profiles;
mod crypto_profiles;
mod xml_profiles;
mod compression_profiles;
mod legacy_profiles;
mod xml_serializer_profiles;
mod comparer_profiles;
mod collection_profiles;
mod uri_profiles;
mod reflection;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug)]
pub(super) enum IntrinsicConstraint {
    Named(&'static str),
    Parameter(usize),
    Generic(&'static str, &'static [IntrinsicConstraint]),
}

#[derive(Clone, Copy, Debug)]
pub(super) struct IntrinsicParameter {
    name: &'static str,
    flags: u16,
    constraints: &'static [IntrinsicConstraint],
}

#[derive(Clone, Debug)]
pub(crate) struct GenericParameterInfo {
    pub name: String,
    pub position: usize,
    pub flags: u16,
    pub declaring_type: TypeHandle,
    pub declaring_method: Option<MethodHandle>,
}

#[derive(Default)]
pub(super) struct GenericConstraintState {
    verified_types: HashSet<TypeHandle>,
    active_types: HashSet<TypeHandle>,
    verified_methods: HashSet<MethodHandle>,
    active_methods: HashSet<MethodHandle>,
    intrinsic_parameters: HashMap<(TypeHandle, usize), TypeHandle>,
    pub(crate) intrinsic_parameter_info: HashMap<TypeHandle, GenericParameterInfo>,
}

fn constraint_error(message: impl Into<String>) -> Error {
    Error::TypeLoad(message.into())
}

fn intrinsic_traits(name:&str)->Option<u8>{
    supplemental_profiles::traits(name).or_else(||intrinsic_parameters::traits(name)).or_else(||expression_profiles::traits(name)).or_else(||crypto_profiles::traits(name)).or_else(||xml_profiles::traits(name).or_else(||compression_profiles::traits(name).or_else(||legacy_profiles::traits(name).or_else(||xml_serializer_profiles::traits(name).or_else(||comparer_profiles::traits(name)))))).or_else(||collection_profiles::traits(name)).or_else(||uri_profiles::traits(name))
}
fn intrinsic_assembly_name(name:&str)->Option<&'static str>{
    supplemental_profiles::assembly_name(name).or_else(||intrinsic_parameters::assembly_name(name)).or_else(||expression_profiles::assembly_name(name)).or_else(||crypto_profiles::assembly_name(name)).or_else(||xml_profiles::assembly_name(name).or_else(||compression_profiles::assembly_name(name).or_else(||legacy_profiles::assembly_name(name).or_else(||xml_serializer_profiles::assembly_name(name).or_else(||comparer_profiles::assembly_name(name)))))).or_else(||collection_profiles::assembly_name(name)).or_else(||uri_profiles::assembly_name(name))
}

fn intrinsic_parameter_definitions(name: &str) -> Option<&'static [IntrinsicParameter]> {
    match name {
        // These adapters are defined by this runtime, not by a framework
        // assembly. Their explicit contract is one unconstrained type parameter;
        // they still use the ordinary arity, closed-type and argument checks.
        "UnityClr.BlockingAsyncEnumerable`1"
        | "UnityClr.BlockingAsyncEnumerator`1"
        | "UnityClr.RegexEnumerator`1"
        | "UnityClr.TypedArrayEnumerator`1" => Some(&[IntrinsicParameter {
            name: "T",
            flags: 0,
            constraints: &[],
        }]),
        _ => intrinsic_parameters::parameters(name).or_else(||expression_profiles::parameters(name)).or_else(||crypto_profiles::parameters(name)).or_else(||xml_profiles::parameters(name).or_else(||compression_profiles::parameters(name).or_else(||legacy_profiles::parameters(name).or_else(||xml_serializer_profiles::parameters(name).or_else(||comparer_profiles::parameters(name)))))).or_else(||collection_profiles::parameters(name)).or_else(||uri_profiles::parameters(name)),
    }
}

impl Runtime {
    pub(super) fn generic_metadata_aliases(&self, aliases: &mut HashMap<TypeHandle, Vec<TypeHandle>>) {
        for (ty, info) in &self.generic_constraints.intrinsic_parameter_info {
            aliases.insert(ty.clone(), vec![info.declaring_type.clone()]);
        }
    }
    pub(super) fn release_generic_metadata(&mut self, graph: &crate::heap::MetadataRoots, dead: &HashSet<ObjectRef>) {
        let domain = self.domain.as_mut().expect("active managed domain");
        let retired = &domain.managed_loading.retired;
        let dead_type = |ty: &TypeHandle| graph.type_owners(ty).iter().any(|owner| dead.contains(owner));
        let dead_method = |method: &MethodHandle| retired.contains(&method.assembly)
            || method.type_args.iter().chain(&method.method_args).any(dead_type);
        let state = &mut domain.generic_constraints;
        state.verified_types.retain(|ty| !dead_type(ty));
        state.active_types.retain(|ty| !dead_type(ty));
        state.verified_methods.retain(|method| !dead_method(method));
        state.active_methods.retain(|method| !dead_method(method));
        state.intrinsic_parameters.retain(|(ty, _), value| !dead_type(ty) && !dead_type(value));
        state.intrinsic_parameter_info.retain(|ty, info| !dead_type(ty) && !dead_type(&info.declaring_type));
    }

    pub(crate) fn is_generic_parameter(&self, ty: &TypeHandle) -> bool {
        (!ty.is_builtin() && ty.token >> 24 == 0x2a)
            || self
                .generic_constraints
                .intrinsic_parameter_info
                .contains_key(ty)
    }

    pub(crate) fn generic_parameter_info(
        &self,
        ty: &TypeHandle,
    ) -> Result<Option<GenericParameterInfo>> {
        if ty.is_builtin() {
            return Ok(self
                .generic_constraints
                .intrinsic_parameter_info
                .get(ty)
                .cloned());
        }
        if ty.token >> 24 != 0x2a {
            return Ok(None);
        }
        let assembly = self.assembly(ty.assembly)?;
        let parameter = assembly
            .generic_params
            .iter()
            .find(|p| p.token == ty.token)
            .ok_or_else(|| constraint_error("invalid generic parameter identity"))?;
        let (owner, method) = if parameter.owner >> 24 == 6 {
            let method = assembly.method(parameter.owner)?;
            (
                method.owner,
                Some(MethodHandle {
                    assembly: ty.assembly,
                    token: parameter.owner,
                    type_args: (Vec::new()).into(),
                    method_args: (Vec::new()).into(),
                }),
            )
        } else {
            (parameter.owner, None)
        };
        Ok(Some(GenericParameterInfo {
            name: parameter.name.clone(),
            position: parameter.number as usize,
            flags: parameter.flags,
            declaring_type: TypeHandle {
                assembly: ty.assembly,
                token: owner,
                generic_args: (Vec::new()).into(),
            },
            declaring_method: method,
        }))
    }

    pub(crate) fn intrinsic_generic_arity(&self, name: &str) -> Option<usize> {
        intrinsic_parameter_definitions(name).map(<[IntrinsicParameter]>::len)
    }

    pub(crate) fn intrinsic_type_known(&self, name: &str) -> bool {
        intrinsic_assembly_name(name).is_some()
    }

    pub(crate) fn intrinsic_type_assembly_name(&self, name: &str) -> Option<&'static str> {
        intrinsic_assembly_name(name)
    }

    fn generic_parameters_for_owner(
        &mut self,
        assembly: usize,
        owner: u32,
    ) -> Result<Vec<GenericParam>> {
        let mut parameters: Vec<_> = self
            .assembly(assembly)?
            .generic_params
            .iter()
            .filter(|p| p.owner == owner)
            .cloned()
            .collect();
        parameters.sort_by_key(|p| p.number);
        for (index, parameter) in parameters.iter().enumerate() {
            if parameter.number as usize != index
                || parameter.flags & !0x3f != 0
                || parameter.flags & 3 == 3
                || parameter.flags & 12 == 12
            {
                return Err(constraint_error(
                    "invalid generic parameter numbering or flags",
                ));
            }
        }
        if parameters.iter().any(|parameter| parameter.flags & 3 != 0) {
            if owner >> 24 == 6 {
                return Err(constraint_error(
                    "generic method parameters cannot declare variance",
                ));
            }
            let definition = self.assembly(assembly)?.type_def(owner)?.clone();
            if definition.flags & 0x20 == 0 {
                let delegate = if let Some(base) = definition
                    .extends
                    .filter(|token| matches!(token >> 24, 1 | 2))
                {
                    let base = self.resolve_type(assembly, base, &[], &[])?;
                    base.is_builtin() && self.base_type_name(&base)? == "System.MulticastDelegate"
                } else {
                    false
                };
                if !delegate {
                    return Err(constraint_error(
                        "generic class parameters cannot declare variance",
                    ));
                }
            }
        }
        if owner >> 24 == 6
            && parameters.len()
                != self
                    .assembly(assembly)?
                    .method(owner)?
                    .signature
                    .generic_arity as usize
        {
            return Err(constraint_error(
                "generic method parameter metadata does not match its signature",
            ));
        }
        // A direct T : U : T cycle is invalid metadata. F-bounds such as
        // T : IComparable<T> are legal and deliberately do not create an edge.
        let image = self.assembly(assembly)?;
        let mut edges = vec![Vec::new(); parameters.len()];
        for (index, parameter) in parameters.iter().enumerate() {
            for token in &parameter.constraints {
                if token >> 24 != 0x1b {
                    continue;
                }
                let mut signature = image
                    .type_specs
                    .get((token & 0x00ff_ffff).wrapping_sub(1) as usize)
                    .ok_or_else(|| constraint_error("invalid constraint TypeSpec token"))?;
                while let TypeSig::Modified { ty, .. } = signature {
                    signature = ty;
                }
                let next = match signature {
                    TypeSig::Var(next) if owner >> 24 == 2 => Some(*next as usize),
                    TypeSig::MVar(next) if owner >> 24 == 6 => Some(*next as usize),
                    _ => None,
                };
                if let Some(next) = next {
                    if next >= parameters.len() {
                        return Err(constraint_error("unbound generic constraint parameter"));
                    }
                    edges[index].push(next);
                }
            }
        }
        fn visit(node: usize, edges: &[Vec<usize>], marks: &mut [u8], depth: usize) -> Result<()> {
            if marks[node] == 2 {
                return Ok(());
            }
            if marks[node] == 1 {
                return Err(constraint_error("cyclic generic parameter constraint"));
            }
            if depth > 128 {
                return Err(constraint_error(
                    "generic parameter constraint chain exceeds 128",
                ));
            }
            marks[node] = 1;
            for &next in &edges[node] {
                visit(next, edges, marks, depth + 1)?;
            }
            marks[node] = 2;
            Ok(())
        }
        let mut marks = vec![0; parameters.len()];
        for index in 0..parameters.len() {
            visit(index, &edges, &mut marks, 0)?;
        }
        Ok(parameters)
    }

    /// Supply formal parameter descriptors when reflecting an open definition.
    pub(crate) fn reflection_type_context(&mut self, ty: &TypeHandle) -> Result<Vec<TypeHandle>> {
        if self.is_generic_parameter(ty) || self.compound_elements.contains_key(ty) {
            return Ok(Vec::new());
        }
        if !ty.generic_args.is_empty() {
            return Ok((ty.generic_args.clone()).into());
        }
        if !ty.is_builtin() {
            return Ok(self
                .generic_parameters_for_owner(ty.assembly, ty.token)?
                .iter()
                .map(|p| TypeHandle::new(ty.assembly, p.token))
                .collect());
        }
        let name = self.base_type_name(ty)?;
        let Some(parameters) = intrinsic_parameter_definitions(&name) else {
            if name
                .rsplit_once('`')
                .and_then(|(_, a)| a.parse::<usize>().ok())
                .unwrap_or(0)
                != 0
            {
                return Err(Error::Unsupported(format!(
                    "intrinsic generic parameter metadata for {name}"
                )));
            }
            return Ok(Vec::new());
        };
        let mut result = Vec::with_capacity(parameters.len());
        for (position, parameter) in parameters.iter().enumerate() {
            let key = (ty.clone(), position);
            if let Some(existing) = self.generic_constraints.intrinsic_parameters.get(&key) {
                result.push(existing.clone());
                continue;
            }
            let token = self.next_builtin;
            self.next_builtin = token
                .checked_add(1)
                .ok_or_else(|| constraint_error("generic identity space exhausted"))?;
            let identity = TypeHandle::builtin(token);
            self.builtin_names.insert(token, parameter.name.into());
            self.generic_constraints.intrinsic_parameter_info.insert(
                identity.clone(),
                GenericParameterInfo {
                    name: parameter.name.into(),
                    position,
                    flags: parameter.flags,
                    declaring_type: ty.clone(),
                    declaring_method: None,
                },
            );
            self.generic_constraints
                .intrinsic_parameters
                .insert(key, identity.clone());
            result.push(identity);
        }
        Ok(result)
    }

    pub(crate) fn reflection_method_context(
        &mut self,
        method: &MethodHandle,
    ) -> Result<(Vec<TypeHandle>, Vec<TypeHandle>)> {
        let definition = self.reflection_method_definition(method)?;
        let owner = self.reflection_method_owner(method, &definition);
        let type_args = self.reflection_type_context(&owner)?;
        let method_args = if !method.method_args.is_empty() {
            method.method_args.to_vec()
        } else if method.assembly == usize::MAX {
            Vec::new()
        } else {
            self.generic_parameters_for_owner(method.assembly, method.token)?
                .iter()
                .map(|p| TypeHandle {
                    assembly: method.assembly,
                    token: p.token,
                    generic_args: (Vec::new()).into(),
                })
                .collect()
        };
        Ok((type_args, method_args))
    }

    fn intrinsic_constraint_type(
        &mut self,
        signature: &IntrinsicConstraint,
        args: &[TypeHandle],
    ) -> Result<TypeHandle> {
        match signature {
            IntrinsicConstraint::Named(name) => Ok(self.builtin_type(name)),
            IntrinsicConstraint::Parameter(index) => args
                .get(*index)
                .cloned()
                .ok_or_else(|| constraint_error("unbound intrinsic generic constraint parameter")),
            IntrinsicConstraint::Generic(name, parameters) => {
                let mut ty = self.builtin_type(name);
                ty.generic_args = parameters
                    .iter()
                    .map(|p| self.intrinsic_constraint_type(p, args))
                    .collect::<Result<_>>()?;
                self.validate_constructed_type(&ty)?;
                Ok(ty)
            }
        }
    }

    fn substituted_parameter_constraints(
        &mut self,
        parameter: &TypeHandle,
        type_args: &[TypeHandle],
        method_args: &[TypeHandle],
    ) -> Result<Vec<TypeHandle>> {
        if parameter.is_builtin() {
            let info = self
                .generic_parameter_info(parameter)?
                .ok_or_else(|| constraint_error("expected generic parameter"))?;
            let name = self.base_type_name(&info.declaring_type)?;
            let spec = intrinsic_parameter_definitions(&name)
                .and_then(|p| p.get(info.position))
                .ok_or_else(|| constraint_error("missing intrinsic parameter metadata"))?;
            return spec
                .constraints
                .iter()
                .map(|c| self.intrinsic_constraint_type(c, type_args))
                .collect();
        }
        let constraints = self
            .assembly(parameter.assembly)?
            .generic_params
            .iter()
            .find(|p| p.token == parameter.token)
            .ok_or_else(|| constraint_error("unknown generic parameter"))?
            .constraints
            .clone();
        constraints
            .into_iter()
            .map(|token| self.resolve_type(parameter.assembly, token, type_args, method_args))
            .collect()
    }

    pub(crate) fn generic_parameter_constraints(
        &mut self,
        parameter: &TypeHandle,
    ) -> Result<Vec<TypeHandle>> {
        let info = self
            .generic_parameter_info(parameter)?
            .ok_or_else(|| constraint_error("expected generic parameter"))?;
        let (type_args, method_args) = if let Some(method) = info.declaring_method {
            self.reflection_method_context(&method)?
        } else {
            (
                self.reflection_type_context(&info.declaring_type)?,
                Vec::new(),
            )
        };
        self.substituted_parameter_constraints(parameter, &type_args, &method_args)
    }

    pub(crate) fn generic_parameter_is_reference(
        &mut self,
        parameter: &TypeHandle,
    ) -> Result<bool> {
        self.generic_parameter_reference_inner(parameter, &mut HashSet::default(), 0)
    }

    fn generic_parameter_reference_inner(
        &mut self,
        parameter: &TypeHandle,
        visited: &mut HashSet<TypeHandle>,
        depth: usize,
    ) -> Result<bool> {
        if depth > 128 {
            return Err(constraint_error(
                "generic constraint nesting exceeds 128 levels",
            ));
        }
        let Some(info) = self.generic_parameter_info(parameter)? else {
            return Ok(!self.is_value_type(parameter)?);
        };
        if info.flags & 4 != 0 {
            return Ok(true);
        }
        if info.flags & 8 != 0 {
            return Ok(false);
        }
        if !visited.insert(parameter.clone()) {
            return Ok(false);
        }
        for constraint in self.generic_parameter_constraints(parameter)? {
            if self.is_generic_parameter(&constraint) {
                if self.generic_parameter_reference_inner(&constraint, visited, depth + 1)? {
                    return Ok(true);
                }
            } else if !self.is_value_type(&constraint)?
                && !self.generic_type_is_interface(&constraint)?
            {
                let name = self.base_type_name(&constraint)?;
                if !matches!(
                    name.as_str(),
                    "System.Object" | "System.ValueType" | "System.Enum"
                ) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub(crate) fn generic_type_is_interface(&self, ty: &TypeHandle) -> Result<bool> {
        if self.is_generic_parameter(ty) {
            return Ok(false);
        }
        if !ty.is_builtin() {
            return Ok(self.assembly(ty.assembly)?.type_def(ty.token)?.flags & 0x20 != 0);
        }
        let name = self.base_type_name(ty)?;
        intrinsic_traits(&name)
            .map(|flags| flags & 1 != 0)
            .ok_or_else(|| Error::Unsupported(format!("intrinsic interface metadata for {name}")))
    }

    pub(crate) fn generic_type_is_byref_like(&self, ty: &TypeHandle) -> Result<bool> {
        if self.is_generic_parameter(ty) {
            return Ok(self
                .generic_parameter_info(ty)?
                .is_some_and(|p| p.flags & 0x20 != 0));
        }
        if ty.is_builtin() {
            let name = self.base_type_name(ty)?;
            return Ok(
                intrinsic_traits(&name).is_some_and(|flags| flags & 16 != 0)
                    || matches!(name.as_str(), "System.Threading.Lock+Scope"),
            );
        }
        self.assembly(ty.assembly)?.has_custom_attribute(
            ty.token,
            "System.Runtime.CompilerServices.IsByRefLikeAttribute",
        )
    }

    fn generic_argument_legal(&mut self, argument: &TypeHandle, flags: u16) -> Result<()> {
        if argument == &TypeHandle::builtin(1)
            || matches!(
                self.compound_elements.get(argument),
                Some((_, CompoundTypeKind::Pointer | CompoundTypeKind::ByRef))
            )
        {
            return Err(constraint_error(
                "void, pointer and byref types cannot be generic arguments",
            ));
        }
        if self.generic_type_is_byref_like(argument)? && flags & 0x20 == 0 {
            return Err(constraint_error(
                "byref-like generic argument requires allows-ref-struct metadata",
            ));
        }
        Ok(())
    }

    pub(crate) fn generic_argument_has_default_constructor(
        &mut self,
        argument: &TypeHandle,
    ) -> Result<bool> {
        if let Some(info) = self.generic_parameter_info(argument)? {
            return Ok(info.flags & (8 | 16) != 0);
        }
        if self.is_value_type(argument)? {
            return Ok(true);
        }
        if self.compound_elements.contains_key(argument) {
            return Ok(false);
        }
        if argument.is_builtin() {
            let name = self.base_type_name(argument)?;
            return intrinsic_traits(&name)
                .map(|flags| flags & 8 != 0)
                .ok_or_else(|| {
                    Error::Unsupported(format!("intrinsic constructor metadata for {name}"))
                });
        }
        let definition = self.assembly(argument.assembly)?.type_def(argument.token)?;
        if definition.flags & 0x20 != 0 {
            return Ok(false);
        }
        for token in &definition.methods {
            let method = self.assembly(argument.assembly)?.method(*token)?;
            if method.name == ".ctor"
                && method.flags & 7 == 6
                && method.signature.has_this
                && method.signature.params.is_empty()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn check_parameter_argument(
        &mut self,
        formal: &TypeHandle,
        argument: &TypeHandle,
        type_args: &[TypeHandle],
        method_args: &[TypeHandle],
    ) -> Result<()> {
        self.validate_constructed_type(argument)?;
        let info = self
            .generic_parameter_info(formal)?
            .ok_or_else(|| constraint_error("missing formal generic parameter"))?;
        self.generic_argument_legal(argument, info.flags)?;
        if info.flags & 4 != 0 {
            let reference = if self.is_generic_parameter(argument) {
                self.generic_parameter_is_reference(argument)?
            } else {
                !self.is_value_type(argument)?
            };
            if !reference {
                return Err(constraint_error(format!(
                    "generic argument violates reference-type constraint on {}",
                    info.name
                )));
            }
        }
        if info.flags & 8 != 0 {
            let nonnullable = if let Some(parameter) = self.generic_parameter_info(argument)? {
                parameter.flags & 8 != 0
            } else {
                self.is_value_type(argument)? && self.nullable_inner(argument)?.is_none()
            };
            if !nonnullable {
                return Err(constraint_error(format!(
                    "generic argument violates nonnullable value-type constraint on {}",
                    info.name
                )));
            }
        }
        if info.flags & 16 != 0 && !self.generic_argument_has_default_constructor(argument)? {
            return Err(constraint_error(format!(
                "generic argument violates public parameterless constructor constraint on {}",
                info.name
            )));
        }
        for constraint in self.substituted_parameter_constraints(formal, type_args, method_args)? {
            if !self.type_assignable(argument, &constraint)? {
                return Err(constraint_error(format!(
                    "generic argument {} does not satisfy {} for {}",
                    self.type_name(argument)?,
                    self.type_name(&constraint)?,
                    info.name
                )));
            }
        }
        Ok(())
    }

    /// Validate every supplied argument before an instantiation can execute.
    pub(crate) fn validate_constructed_type(&mut self, ty: &TypeHandle) -> Result<()> {
        self.check_type_nesting(ty, 0)?;
        if self.is_generic_parameter(ty)
            || self.compound_elements.contains_key(ty)
            || ty.generic_args.is_empty()
        {
            return Ok(());
        }
        if self.generic_constraints.verified_types.contains(ty) {
            return Ok(());
        }
        if self.generic_constraints.active_types.len() >= 128 {
            return Err(constraint_error(
                "generic instantiation constraint recursion exceeds 128",
            ));
        }
        if !self.generic_constraints.active_types.insert(ty.clone()) {
            // An F-bound may refer back to the instantiation whose base/interface
            // graph is being checked. Assignability has its own cycle guard.
            return Ok(());
        }
        let result = (|| {
            let definition = TypeHandle::new(ty.assembly, ty.token);
            let parameters = self.reflection_type_context(&definition)?;
            if parameters.len() != ty.generic_args.len() {
                return Err(constraint_error(
                    "generic type argument count does not match its definition",
                ));
            }
            for (parameter, argument) in parameters.iter().zip(&ty.generic_args) {
                self.check_parameter_argument(parameter, argument, &ty.generic_args, &[])?;
            }
            Ok(())
        })();
        self.generic_constraints.active_types.remove(ty);
        if result.is_ok() {
            self.generic_constraints.verified_types.insert(ty.clone());
        }
        result
    }

    pub(crate) fn validate_method_constraints(&mut self, method: &MethodHandle) -> Result<()> {
        for argument in method.type_args.iter().chain(&method.method_args) {
            self.check_type_nesting(argument, 0)?;
        }
        if method.assembly == usize::MAX
            || self.generic_constraints.verified_methods.contains(method)
        {
            return Ok(());
        }
        if self.generic_constraints.active_methods.len() >= 128 {
            return Err(constraint_error(
                "generic method constraint recursion exceeds 128",
            ));
        }
        if !self
            .generic_constraints
            .active_methods
            .insert(method.clone())
        {
            return Ok(());
        }
        let result = (|| {
            let definition = self
                .assembly(method.assembly)?
                .method(method.token)?
                .clone();
            let owner = TypeHandle {
                assembly: method.assembly,
                token: definition.owner,
                generic_args: (method.type_args.clone()).into(),
            };
            self.validate_constructed_type(&owner)?;
            let parameters = self.generic_parameters_for_owner(method.assembly, method.token)?;
            if parameters.len() != method.method_args.len() {
                return Err(constraint_error(
                    "generic method argument count does not match its definition",
                ));
            }
            let type_args = self.reflection_type_context(&owner)?;
            for (parameter, argument) in parameters.iter().zip(&method.method_args) {
                let formal = TypeHandle::new(method.assembly, parameter.token);
                self.check_parameter_argument(&formal, argument, &type_args, &method.method_args)?;
            }
            Ok(())
        })();
        self.generic_constraints.active_methods.remove(method);
        if result.is_ok() {
            self.generic_constraints
                .verified_methods
                .insert(method.clone());
        }
        result
    }

    /// Metadata reflection may describe open types, but execution and storage
    /// require a closed instantiation with all nested constraints satisfied.
    pub(crate) fn validate_runtime_instantiation(&mut self, ty: &TypeHandle) -> Result<()> {
        self.check_type_nesting(ty, 0)?;
        self.validate_constructed_type(ty)?;
        if self.reflection_contains_generic_parameters(ty)? {
            return Err(constraint_error(
                "cannot execute or allocate an open generic type",
            ));
        }
        Ok(())
    }

    pub(crate) fn check_type_nesting(&self, ty: &TypeHandle, initial_depth: usize) -> Result<()> {
        let mut pending = vec![(ty, initial_depth)];
        while let Some((ty, depth)) = pending.pop() {
            if depth > 128 {
                return Err(constraint_error("type nesting exceeds 128 levels"));
            }
            if let Some((element, _)) = self.compound_elements.get(ty) {
                pending.push((element, depth + 1));
            }
            pending.extend(ty.generic_args.iter().map(|argument| (argument, depth + 1)));
        }
        Ok(())
    }

    pub(crate) fn generic_type_is_abstract(&self, ty: &TypeHandle) -> Result<bool> {
        if !ty.is_builtin() {
            return Ok(self.assembly(ty.assembly)?.type_def(ty.token)?.flags & 0x80 != 0);
        }
        let name = self.base_type_name(ty)?;
        intrinsic_traits(&name)
            .map(|flags| flags & 2 != 0)
            .ok_or_else(|| Error::Unsupported(format!("intrinsic type attributes for {name}")))
    }
}
