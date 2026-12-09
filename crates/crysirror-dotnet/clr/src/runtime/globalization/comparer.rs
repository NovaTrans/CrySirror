use super::*;

impl Runtime {
    fn global_new_comparer(&mut self, name: &str, flags: i32, ordinal: bool) -> Result<Value> {
        let text = Value::Object(self.string(name)?);
        self.global_instance(
            if ordinal { ORDINAL } else { CULTURAL },
            &[(NAME, text), (OPTIONS, Value::I32(flags))],
        )
    }
    pub(super) fn global_comparer_factory(&mut self, kind: i32) -> Result<Value> {
        if !(0..=5).contains(&kind) {
            return Err(argument("comparisonType"));
        }
        let (name, flags, ordinal, cache) = match kind {
            0 | 1 => (self.globalization_current_name(false)?, kind, false, None),
            2 => (String::new(), 0, false, Some(INVARIANT_FACTORY)),
            3 => (String::new(), 1, false, Some(INVARIANT_IGNORE_FACTORY)),
            4 => (String::new(), ORDINAL_OPTION, true, Some(ORDINAL_FACTORY)),
            _ => (
                String::new(),
                IGNORE_ORDINAL_OPTION,
                true,
                Some(IGNORE_FACTORY),
            ),
        };
        if let Some(token) = cache {
            if let Some(value) = self.global_static(token) {
                return Ok(value);
            }
        }
        let value = self.global_new_comparer(&name, flags, ordinal)?;
        if let Some(token) = cache {
            self.global_set_static(STRING_COMPARER, token, value.clone());
        }
        Ok(value)
    }
    pub(super) fn global_string_hash(
        &mut self,
        name: &str,
        flags: i32,
        value: &Value,
    ) -> VmResult<i32> {
        if matches!(value, Value::Null) {
            return Err(null("obj").into());
        }
        let text = self.string_value(value)?;
        self.global_work(text.len())?;
        if flags == ORDINAL_OPTION {
            return Ok(self.modern_hash(value, &TypeHandle::builtin(14))?);
        }
        Ok(if flags == IGNORE_ORDINAL_OPTION {
            hash_bytes(
                icu::change_case(&text, true, "", true)?
                    .into_iter()
                    .flat_map(u16::to_le_bytes),
            )
        } else {
            hash_bytes(icu::sort_key(name, flags, &text)?)
        })
    }
    fn global_object_override_receiver(
        &mut self,
        target: &CallTarget,
        value: &Value,
    ) -> Result<Value> {
        // Native dispatch bypasses the interpreter's callvirt unboxing step.
        // A value-type override must receive an interior reference to the
        // original box, so mutations and references survive a callback GC.
        if matches!(target, CallTarget::Managed(_)) {
            let owner = self.target_owner(target)?;
            if self.is_value_type(&owner)? {
                if let Value::Object(object) = value {
                    if matches!(self.heap.get(*object)?,ObjectData::Boxed{ty,..} if ty==&owner) {
                        return Ok(Value::ByRef(ManagedByRef::Boxed(*object)));
                    }
                }
            }
        }
        Ok(value.clone())
    }
    fn global_object_equals(&mut self, left: &Value, right: &Value) -> VmResult<bool> {
        if left == right {
            return Ok(true);
        }
        if matches!(left, Value::Null) | matches!(right, Value::Null) {
            return Ok(false);
        }
        let owner = self.builtin_type("System.Object");
        let e = ExternalMethod {
            owner: owner.clone(),
            name: "Equals".into(),
            signature: MethodSig {
                has_this: true,
                explicit_this: false,
                generic_arity: 0,
                params: vec![TypeSig::Object],
                return_type: TypeSig::Bool,
                calling_convention: 0,
                sentinel: None,
            },
            assembly: usize::MAX,
            method_args: vec![],
            method_token: None,
        };
        let target = self.virtual_target(CallTarget::External(std::sync::Arc::new(e)), left)?;
        let actual = self.value_type(left)?;
        if matches!(&target,CallTarget::External(e) if e.owner==owner)
            && !self.is_value_type(&actual)?
        {
            return Ok(false);
        }
        let receiver = self.global_object_override_receiver(&target, left)?;
        Ok(self
            .invoke_target(target, vec![receiver, right.clone()])?
            .ok_or_else(|| invalid("Object.Equals returned void"))?
            .as_i32()?
            != 0)
    }
    fn global_object_hash(&mut self, value: &Value) -> VmResult<Option<Value>> {
        let owner = self.builtin_type("System.Object");
        let method = ExternalMethod {
            owner: owner.clone(),
            name: "GetHashCode".into(),
            signature: MethodSig {
                has_this: true,
                explicit_this: false,
                generic_arity: 0,
                params: vec![],
                return_type: TypeSig::I4,
                calling_convention: 0,
                sentinel: None,
            },
            assembly: usize::MAX,
            method_args: vec![],
            method_token: None,
        };
        let target = self.virtual_target(CallTarget::External(std::sync::Arc::new(method)), value)?;
        let actual = self.value_type(value)?;
        if matches!(&target,CallTarget::External(e) if e.owner==owner)
            && self.is_value_type(&actual)?
        {
            let unboxed = self.unbox_for_type(value.clone(), &actual)?;
            return Ok(Some(Value::I32(self.modern_hash(&unboxed, &actual)?)));
        }
        let receiver = self.global_object_override_receiver(&target, value)?;
        self.invoke_target(target, vec![receiver])
    }
    pub(super) fn global_comparer_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        owner: &str,
        p: &[&str],
        r: &str,
    ) -> VmResult<Option<Value>> {
        if !e.signature.has_this {
            if owner != STRING_COMPARER || !e.owner.generic_args.is_empty() {
                return Err(unsupported(e));
            }
            let factory = match e.name.as_str() {
                "get_CurrentCulture" => Some(0),
                "get_CurrentCultureIgnoreCase" => Some(1),
                "get_InvariantCulture" => Some(2),
                "get_InvariantCultureIgnoreCase" => Some(3),
                "get_Ordinal" => Some(4),
                "get_OrdinalIgnoreCase" => Some(5),
                _ => None,
            };
            if let Some(kind) = factory {
                if !p.is_empty() || r != STRING_COMPARER {
                    return Err(unsupported(e));
                }
                return Ok(Some(self.global_comparer_factory(kind)?));
            }
            if e.name == "FromComparison"
                && p == ["System.StringComparison"]
                && r == STRING_COMPARER
            {
                return Ok(Some(self.global_comparer_factory(args[0].as_i32()?)?));
            }
            if e.name == "Create"
                && (p == [CULTURE, "System.Boolean"]
                    || p == [CULTURE, "System.Globalization.CompareOptions"])
                && r == STRING_COMPARER
            {
                let name = self.global_culture_argument(&args[0])?;
                let flags = if p[1] == "System.Boolean" {
                    i32::from(args[1].as_i32()? != 0)
                } else {
                    args[1].as_i32()?
                };
                options(flags, false, true)?;
                return Ok(Some(self.global_new_comparer(&name, flags, false)?));
            }
            return Err(unsupported(e));
        }
        if owner == STRING_COMPARER
            && e.name == ".ctor"
            && p.is_empty()
            && r == "System.Void"
            && e.owner.generic_args.is_empty()
        {
            if !self.assignable(&args[0], &e.owner)? {
                return Err(unsupported(e));
            }
            return Ok(None);
        }
        let actual = self.value_type(&args[0])?;
        let actual_name = self.base_type_name(&actual)?;
        if !actual.is_builtin() || !matches!(actual_name.as_str(), ORDINAL | CULTURAL) {
            return Err(unsupported(e));
        }
        let generic = matches!(
            owner,
            "System.Collections.Generic.IComparer`1"
                | "System.Collections.Generic.IEqualityComparer`1"
        );
        if generic && e.owner.generic_args != [TypeHandle::builtin(14)]
            || !generic && !e.owner.generic_args.is_empty()
        {
            return Err(unsupported(e));
        }
        let interface_compare = matches!(
            owner,
            "System.Collections.Generic.IComparer`1" | "System.Collections.IComparer"
        );
        let interface_equal = matches!(
            owner,
            "System.Collections.Generic.IEqualityComparer`1"
                | "System.Collections.IEqualityComparer"
        );
        if !(generic
            || interface_compare
            || interface_equal
            || matches!(
                owner,
                STRING_COMPARER | ORDINAL | CULTURAL | "System.Object"
            ))
        {
            return Err(unsupported(e));
        }
        if interface_compare && e.name != "Compare"
            || interface_equal && !matches!(e.name.as_str(), "Equals" | "GetHashCode")
        {
            return Err(unsupported(e));
        }
        let name = self.global_name(&args[0])?;
        let flags = self.global_get(&args[0], OPTIONS)?.as_i32()?;
        if !generic && !interface_compare && !interface_equal {
            if e.name == "Equals" && p == ["System.Object"] && r == "System.Boolean" {
                let other = self.value_type(&args[1]).ok();
                let equal = other.as_ref() == Some(&actual)
                    && self.global_get(&args[1], OPTIONS)?.as_i32()? == flags
                    && self.global_name(&args[1])? == name;
                return Ok(Some(Value::I32(i32::from(equal))));
            }
            if e.name == "GetHashCode" && p.is_empty() && r == "System.Int32" {
                return Ok(Some(Value::I32(hash_bytes(name.bytes()) ^ flags)));
            }
            if e.name == "ToString" && p.is_empty() && r == "System.String" {
                return Ok(Some(Value::Object(self.string(&actual_name)?)));
            }
        }
        if owner == "System.Object" {
            return Err(unsupported(e));
        }
        let object_params = matches!(
            owner,
            "System.Collections.IComparer" | "System.Collections.IEqualityComparer"
        ) || !generic && p.first() == Some(&"System.Object");
        let parameter = if object_params {
            "System.Object"
        } else {
            "System.String"
        };
        let arity = if e.name == "GetHashCode" { 1 } else { 2 };
        if !matches!(e.name.as_str(), "Compare" | "Equals" | "GetHashCode")
            || p != vec![parameter; arity]
            || r != if e.name == "Equals" {
                "System.Boolean"
            } else {
                "System.Int32"
            }
        {
            return Err(unsupported(e));
        }
        if object_params {
            let left = &args[1];
            let right = args.get(2);
            if e.name == "GetHashCode" {
                if matches!(left, Value::Null) {
                    return Err(null("obj").into());
                }
                if !self.global_type(left, "System.String")? {
                    return self.global_object_hash(left);
                }
            } else {
                let right = right.unwrap();
                if left == right {
                    return Ok(Some(Value::I32(i32::from(e.name == "Equals"))));
                }
                if matches!(left, Value::Null) || matches!(right, Value::Null) {
                    return Ok(Some(Value::I32(if e.name == "Equals" {
                        0
                    } else {
                        (!matches!(left, Value::Null)).cmp(&!matches!(right, Value::Null)) as i32
                    })));
                }
                if !self.global_type(left, "System.String")?
                    || !self.global_type(right, "System.String")?
                {
                    if e.name == "Equals" {
                        return Ok(Some(Value::I32(i32::from(
                            self.global_object_equals(left, right)?,
                        ))));
                    }
                    let actual = self.value_type(left)?;
                    let scalar = actual.is_builtin() && matches!(actual.token, 2..=13 | 24 | 25);
                    let enum_storage = self.enum_storage_type(&actual)?;
                    if scalar || enum_storage.is_some() {
                        if self.value_type(right)? != actual {
                            return Err(argument(
                                "object must have the same primitive or enum type",
                            )
                            .into());
                        }
                        let a = self.unbox_for_type(left.clone(), &actual)?;
                        let b = self.unbox_for_type(right.clone(), &actual)?;
                        let comparison_type = enum_storage.unwrap_or(actual);
                        return Ok(Some(Value::I32(self.linq_compare(
                            &comparison_type,
                            &a,
                            &b,
                            &Value::Null,
                        )?)));
                    }
                    if self.global_type(left, "System.String")? {
                        return Err(argument("object must be a string").into());
                    }
                    let comparable = self.builtin_type("System.IComparable");
                    if !self.assignable(left, &comparable)? {
                        return Err(argument("object must implement IComparable").into());
                    }
                    return self.linq_interface(
                        left.clone(),
                        "System.IComparable",
                        vec![],
                        "CompareTo",
                        vec![TypeSig::Object],
                        TypeSig::I4,
                        std::slice::from_ref(right),
                    );
                }
            }
        }
        let value = if e.name == "GetHashCode" {
            self.global_string_hash(&name, flags, &args[1])?
        } else {
            let compared = self.global_compare_text(&name, flags, &args[1], &args[2])?;
            if e.name == "Equals" {
                i32::from(compared == 0)
            } else {
                compared
            }
        };
        Ok(Some(Value::I32(value)))
    }
}
