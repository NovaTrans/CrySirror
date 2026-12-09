//! Default instance and constrained static interface dispatch.
//! Class implementations take precedence; the remaining interface candidates
//! retain constructed metadata identity and CLI specificity/variance rules.
use super::*;

impl Runtime {
    fn implemented_interfaces(&mut self, actual: &TypeHandle) -> Result<Vec<TypeHandle>> {
        let mut owners = Vec::new();
        let mut current = Some(actual.clone());
        let mut seen = HashSet::default();
        while let Some(owner) = current {
            if owner.is_builtin() {
                break;
            }
            if owners.len() >= 128 || !seen.insert(owner.clone()) {
                return Err(Error::TypeLoad("cyclic or excessively deep interface hierarchy".into()));
            }
            let definition = self.assembly(owner.assembly)?.type_def(owner.token)?.clone();
            owners.push(owner.clone());
            current = match definition.extends {
                Some(token) => Some(self.resolve_type(owner.assembly, token, &owner.generic_args, &[])?),
                None => None,
            };
        }
        // Build inherited interface maps in metadata order, retaining which
        // class introduced each entry. Default dispatch then visits the newly
        // introduced interfaces on derived classes before inherited entries.
        let mut groups = Vec::new();
        let mut seen = HashSet::default();
        for owner in owners.into_iter().rev() {
            let mut group = Vec::new();
            for interface in self.declared_interface_closure(&owner)? {
                if seen.insert(interface.clone()) {
                    group.push(interface);
                }
            }
            if self.generic_type_is_interface(&owner)? && seen.insert(owner.clone()) {
                group.push(owner);
            }
            groups.push(group);
        }
        Ok(groups.into_iter().rev().flatten().collect())
    }

    pub(crate) fn default_interface_implementation(
        &mut self,
        target: &CallTarget,
        actual: &TypeHandle,
    ) -> Result<Option<CallTarget>> {
        let declared = self.target_owner(target)?;
        if declared.is_builtin() {
            return Ok(None);
        }
        let interfaces = self.implemented_interfaces(actual)?;
        if let Some(body) = self.select_default_interface_implementation(target, &interfaces, false)? {
            return Ok(Some(body));
        }
        self.select_default_interface_implementation(target, &interfaces, true)
    }

    fn default_interface_candidate(
        &mut self,
        target: &CallTarget,
        owner: &TypeHandle,
        variant_fallback: bool,
    ) -> Result<Option<CallTarget>> {
        if owner.is_builtin() {
            return Ok(None);
        }
        let declared = self.target_owner(target)?;
        let same_definition = owner.assembly == declared.assembly && owner.token == declared.token;
        if same_definition {
            let slot = if owner == &declared {
                Some(target.clone())
            } else if variant_fallback {
                self.variant_interface_slot(target, owner)?
            } else {
                None
            };
            if let Some(CallTarget::Managed(method)) = &slot {
                let definition = self.assembly(method.assembly)?.method(method.token)?;
                if definition.flags & 0x400 == 0 && definition.body.is_some() {
                    return Ok(slot);
                }
            }
            return Ok(None);
        }
        if !self.type_assignable(owner, &declared)? {
            return Ok(None);
        }
        let method_args = match target {
            CallTarget::Managed(method) => method.method_args.clone(),
            CallTarget::External(method) => (method.method_args.clone()).into(),
        };
        let implementations: Vec<_> = self
            .assembly(owner.assembly)?
            .method_impls
            .iter()
            .filter(|implementation| implementation.class == owner.token)
            .cloned()
            .collect();
        for implementation in implementations {
            let mut declaration = self.resolve_method(
                owner.assembly, implementation.declaration, &owner.generic_args, &method_args,
            )?;
            match &mut declaration {
                CallTarget::Managed(method) => method.method_args = method_args.clone(),
                CallTarget::External(method) => std::sync::Arc::make_mut(method).method_args = (method_args.clone()).into(),
            }
            let mut matches = self.same_declared_slot(&declaration, target)?;
            if !matches && variant_fallback {
                let declaration_owner = self.target_owner(&declaration)?;
                if let Some(slot) = self.variant_interface_slot(target, &declaration_owner)? {
                    matches = self.same_declared_slot(&declaration, &slot)?;
                }
            }
            if matches {
                let mut body = self.resolve_method(
                    owner.assembly, implementation.body, &owner.generic_args, &method_args,
                )?;
                match &mut body {
                    CallTarget::Managed(method) => method.method_args = method_args.clone(),
                    CallTarget::External(method) => std::sync::Arc::make_mut(method).method_args = (method_args.clone()).into(),
                }
                // For variant lookup, one interface may provide multiple
                // MethodImpls for different constructed forms of this slot.
                // The first matching declaration in its metadata is selected.
                return Ok(Some(body));
            }
        }
        Ok(None)
    }

    fn select_default_interface_implementation(
        &mut self,
        target: &CallTarget,
        interfaces: &[TypeHandle],
        variant_fallback: bool,
    ) -> Result<Option<CallTarget>> {
        let mut candidates: Vec<Option<(TypeHandle, CallTarget)>> = Vec::new();
        for owner in interfaces {
            let Some(body) = self.default_interface_candidate(target, owner, variant_fallback)? else {
                continue;
            };
            let mut insert = true;
            let mut replaced = false;
            for existing in &mut candidates {
                let Some((previous, _)) = existing else { continue; };
                if previous == owner {
                    insert = false;
                    break;
                }
                // Different instantiations of one variant interface tie. A
                // covariance conversion alone must not reorder that family.
                if variant_fallback && previous.assembly == owner.assembly && previous.token == owner.token {
                    continue;
                }
                if self.type_assignable(owner, previous)? {
                    // Preserve the old candidate's position when a more
                    // specific interface replaces it: ordered variant lookup
                    // must not move it behind unrelated survivors.
                    if replaced {
                        *existing = None;
                    } else {
                        *existing = Some((owner.clone(), body.clone()));
                        replaced = true;
                    }
                    insert = false;
                } else if self.type_assignable(previous, owner)? {
                    insert = false;
                    break;
                }
            }
            if insert {
                candidates.push(Some((owner.clone(), body)));
            }
        }
        let mut remaining = candidates.into_iter().flatten();
        let Some((_, implementation)) = remaining.next() else { return Ok(None); };
        if !variant_fallback && remaining.next().is_some() {
            return Err(managed(
                "System.Runtime.AmbiguousImplementationException",
                "multiple most-specific default interface implementations",
            ));
        }
        if let CallTarget::Managed(method) = &implementation {
            if self.assembly(method.assembly)?.method(method.token)?.flags & 0x400 != 0 {
                return Err(managed(
                    "System.EntryPointNotFoundException",
                    "most-specific interface method is abstract",
                ));
            }
        }
        Ok(Some(implementation))
    }

    pub(crate) fn constrained_static_target(
        &mut self,
        target: CallTarget,
        constraint: &TypeHandle,
    ) -> Result<CallTarget> {
        let declared = self.target_owner(&target)?;
        if declared.is_builtin() {
            if let Some(selected) = self.numeric_types_static_target(&target, constraint)? {
                return Ok(selected);
            }
            if let Some(selected) = self.big_integer_static_target(&target, constraint)? {
                return Ok(selected);
            }
            if let Some(selected) = self.timespan_static_target(&target, constraint)? {
                return Ok(selected);
            }
            if let Some(selected) = self.datetime_static_target(&target, constraint)? {
                return Ok(selected);
            }
            return Err(Error::Unsupported(
                "constrained static dispatch to an intrinsic interface".into(),
            ));
        }
        let CallTarget::Managed(method) = &target else {
            return Err(invalid(
                "static interface call requires a method definition",
            ));
        };
        let definition = self.assembly(method.assembly)?.method(method.token)?;
        if definition.flags & 0x50 != 0x50
            || definition.signature.has_this
            || self
                .assembly(declared.assembly)?
                .type_def(declared.token)?
                .flags
                & 0x20
                == 0
        {
            return Err(invalid(
                "constrained static call requires a virtual static interface method",
            ));
        }
        if !self.type_assignable(constraint, &declared)? {
            return Err(managed(
                "System.InvalidCastException",
                "constraint does not implement the static interface",
            ));
        }
        if let Some(body) = self.interface_implementation(&target, constraint)? {
            return Ok(body);
        }
        if let Some(body) = self.default_interface_implementation(&target, constraint)? {
            return Ok(body);
        }
        Err(managed(
            "System.EntryPointNotFoundException",
            "static interface implementation is missing",
        ))
    }
}
