//! Fixed CoreCLR 8 comparer selection, delegate factories and object bridges.
//! Closures, cultures and cached defaults remain ordinary traced managed data.
use super::*;
mod structural;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_dev32;

const ORDER: &str = "System.Collections.Generic.Comparer`1";
const ENUM_EQUAL: &str = "System.Collections.Generic.EnumEqualityComparer`1";
const EQUAL: &str = "System.Collections.Generic.EqualityComparer`1";
const NONGENERIC: &str = "System.Collections.Comparer";
const IDENTITY: &str = "System.Collections.Generic.ReferenceEqualityComparer";
const DEFAULT: u32 = 0xfa12_0001;
const DEFAULT_INVARIANT: u32 = 0xfa12_0002;
const FUNCTION: u32 = 0xfa12_0003;
const HASH_FUNCTION: u32 = 0xfa12_0004;
const CULTURE: u32 = 0xfa12_0005;

fn family(name: &str) -> Option<bool> {
    match name {
        ORDER
        | "System.Collections.Generic.GenericComparer`1"
        | "System.Collections.Generic.ObjectComparer`1"
        | "System.Collections.Generic.NullableComparer`1"
        | "System.Collections.Generic.EnumComparer`1"
        | "System.Collections.Generic.ComparisonComparer`1" => Some(false),
        EQUAL
        | "System.Collections.Generic.GenericEqualityComparer`1"
        | "System.Collections.Generic.ObjectEqualityComparer`1"
        | "System.Collections.Generic.NullableEqualityComparer`1"
        | "System.Collections.Generic.EnumEqualityComparer`1"
        | "System.Collections.Generic.DelegateEqualityComparer`1" => Some(true),
        _ => None,
    }
}
fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "comparer member/signature {} {:?}",
        e.name, e.signature
    ))
    .into()
}
fn get(vm: &Runtime, value: &Value, token: u32) -> Result<Value> {
    match vm.heap.get(value.as_object()?)? {
        ObjectData::Instance { ty, fields } => Ok(fields
            .get(&field(ty, token))
            .cloned()
            .unwrap_or(Value::Null)),
        _ => Err(invalid("comparer receiver is not an instance")),
    }
}
fn put(vm: &mut Runtime, value: &Value, token: u32, contents: Value) -> Result<()> {
    match vm.heap.get_mut(value.as_object()?)? {
        ObjectData::Instance { ty, fields } => {
            fields.insert(field(ty, token), contents);
            Ok(())
        }
        _ => Err(invalid("comparer receiver is not an instance")),
    }
}

pub(crate) fn parents(
    vm: &mut Runtime,
    name: &str,
    ty: &TypeHandle,
) -> Vec<(&'static str, Vec<TypeHandle>)> {
    if let Some(parents) = structural::parents(name, ty) {
        return parents;
    }
    if matches!(
        name,
        "System.Collections.Generic.NullableComparer`1"
            | "System.Collections.Generic.NullableEqualityComparer`1"
    ) && ty.generic_args.len() == 1
    {
        let mut element = vm.builtin_type("System.Nullable`1");
        element.generic_args = ty.generic_args.clone();
        return vec![(
            if name.contains("Equality") {
                EQUAL
            } else {
                ORDER
            },
            vec![element],
        )];
    }
    if name == ENUM_EQUAL && ty.generic_args.len() == 1 {
        return vec![(EQUAL, ty.generic_args.to_vec()), ("System.Runtime.Serialization.ISerializable", vec![])];
    }
    if let Some(equal) = family(name) {
        if name != ORDER && name != EQUAL && ty.generic_args.len() == 1 {
            return vec![(if equal { EQUAL } else { ORDER }, (ty.generic_args.clone()).into())];
        }
    }
    match name {
        NONGENERIC => vec![("System.Collections.IComparer", vec![])],
        IDENTITY => vec![
            ("System.Collections.IEqualityComparer", vec![]),
            (
                "System.Collections.Generic.IEqualityComparer`1",
                vec![TypeHandle::builtin(28)],
            ),
        ],
        _ => vec![],
    }
}

pub(crate) fn resolve_intrinsic_field(
    vm: &mut Runtime,
    owner: &TypeHandle,
    name: &str,
    assembly: usize,
    signature: &TypeSig,
    method_args: &[TypeHandle],
) -> Result<Option<FieldHandle>> {
    if !owner.is_builtin()
        || vm.base_type_name(owner)? != NONGENERIC
        || !owner.generic_args.is_empty()
        || !matches!(name, "Default" | "DefaultInvariant")
    {
        return Ok(None);
    }
    if !matches!(signature, TypeSig::Class(_))
        || vm.resolve_sig(assembly, signature, &[], method_args)? != *owner
    {
        return Err(Error::MissingField(format!(
            "Comparer::{name} has an incompatible signature"
        )));
    }
    vm.comparer_nongeneric_default(name == "DefaultInvariant")?;
    Ok(Some(field(
        owner,
        if name == "DefaultInvariant" {
            DEFAULT_INVARIANT
        } else {
            DEFAULT
        },
    )))
}

impl Runtime {
    pub(crate) fn is_cached_default_comparer(
        &self,
        value: &Value,
        element: &TypeHandle,
        equal: bool,
    ) -> bool {
        let Some(token) = self.builtins.get(if equal { EQUAL } else { ORDER }) else {
            return false;
        };
        let mut owner = TypeHandle::builtin(*token);
        owner.generic_args = (vec![element.clone()]).into();
        self.statics.get(&field(&owner, DEFAULT)) == Some(value)
    }
    fn comparer_instance(
        &mut self,
        name: &str,
        args: Vec<TypeHandle>,
        fields: Vec<(u32, Value)>,
    ) -> Result<Value> {
        let mut ty = self.builtin_type(name);
        ty.generic_args = (args).into();
        let fields = fields
            .into_iter()
            .map(|(k, v)| (field(&ty, k), v))
            .collect();
        Ok(Value::Object(
            self.heap.allocate(ObjectData::Instance { ty, fields })?,
        ))
    }
    fn comparer_base(&mut self, ty: &TypeHandle) -> Result<Option<(TypeHandle, bool)>> {
        let mut current = ty.clone();
        let mut seen = HashSet::default();
        loop {
            if current.is_builtin() {
                return Ok(family(&self.base_type_name(&current)?).map(|equal| (current, equal)));
            }
            if !seen.insert(current.clone()) || seen.len() > 128 {
                return Err(Error::TypeLoad("cyclic comparer inheritance".into()));
            }
            let Some(token) = self
                .assembly(current.assembly)?
                .type_def(current.token)?
                .extends
            else {
                return Ok(None);
            };
            current = self.resolve_type(current.assembly, token, &current.generic_args, &[])?;
        }
    }
    fn comparer_element(&mut self, base: &TypeHandle) -> Result<TypeHandle> {
        if base.generic_args.len() != 1 {
            return Err(invalid("comparer requires one type argument"));
        }
        let name = self.base_type_name(base)?;
        if matches!(
            name.as_str(),
            "System.Collections.Generic.NullableComparer`1"
                | "System.Collections.Generic.NullableEqualityComparer`1"
        ) {
            let mut ty = self.builtin_type("System.Nullable`1");
            ty.generic_args = base.generic_args.clone();
            Ok(ty)
        } else {
            Ok(base.generic_args[0].clone())
        }
    }
    pub(crate) fn comparer_signature(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        has_this: bool,
        params: &[TypeHandle],
        result: &TypeHandle,
    ) -> bool {
        let s = &e.signature;
        if s.has_this != has_this
            || s.explicit_this
            || s.calling_convention != 0
            || s.sentinel.is_some()
            || s.generic_arity != 0
            || !e.method_args.is_empty()
            || s.params.len() != params.len()
            || args.len() != params.len() + usize::from(has_this)
        {
            return false;
        }
        s.params
            .iter()
            .zip(params)
            .chain(std::iter::once((&s.return_type, result)))
            .all(|(sig, ty)| {
                self.linq_signature_type_kind(e, sig, 0)
                    && self
                        .resolve_sig(e.assembly, sig, &e.owner.generic_args, &[])
                        .ok()
                        .as_ref()
                        == Some(ty)
            })
    }
    pub(super) fn comparer_default(&mut self, element: &TypeHandle, equal: bool) -> Result<Value> {
        let mut base = self.builtin_type(if equal { EQUAL } else { ORDER });
        base.generic_args = (vec![element.clone()]).into();
        let key = field(&base, DEFAULT);
        if let Some(value) = self.statics.get(&key) {
            return Ok(value.clone());
        }
        let mut contract = self.builtin_type(if equal {
            "System.IEquatable`1"
        } else {
            "System.IComparable`1"
        });
        contract.generic_args = (vec![element.clone()]).into();
        let (kind, argument) = if self.type_assignable(element, &contract)? {
            (
                if equal {
                    "GenericEqualityComparer"
                } else {
                    "GenericComparer"
                },
                element.clone(),
            )
        } else if let Some(inner) = self.nullable_inner(element)? {
            (
                if equal {
                    "NullableEqualityComparer"
                } else {
                    "NullableComparer"
                },
                inner,
            )
        } else if self.enum_storage_type(element)?.is_some() {
            (
                if equal {
                    "EnumEqualityComparer"
                } else {
                    "EnumComparer"
                },
                element.clone(),
            )
        } else {
            (
                if equal {
                    "ObjectEqualityComparer"
                } else {
                    "ObjectComparer"
                },
                element.clone(),
            )
        };
        let value = self.comparer_instance(
            &format!("System.Collections.Generic.{kind}`1"),
            vec![argument],
            vec![],
        )?;
        self.statics.insert(key, value.clone());
        Ok(value)
    }
    fn comparer_nongeneric_default(&mut self, invariant: bool) -> Result<Value> {
        let ty = self.builtin_type(NONGENERIC);
        let key = field(
            &ty,
            if invariant {
                DEFAULT_INVARIANT
            } else {
                DEFAULT
            },
        );
        if let Some(value) = self.statics.get(&key) {
            return Ok(value.clone());
        }
        // One type initialization captures CurrentCulture for Default and also
        // constructs DefaultInvariant. This host initializes on the first use.
        let current = self.globalization_current_name(false)?;
        for (token, name) in [(DEFAULT, current.as_str()), (DEFAULT_INVARIANT, "")] {
            let name = Value::Object(self.string(name)?);
            let value = self.comparer_instance(NONGENERIC, vec![], vec![(CULTURE, name)])?;
            self.statics.insert(field(&ty, token), value);
        }
        Ok(self.statics[&key].clone())
    }
    pub(crate) fn comparer_compare_default_objects(
        &mut self,
        left: &Value,
        right: &Value,
    ) -> VmResult<i32> {
        let comparer = self.comparer_nongeneric_default(false)?;
        self.comparer_compare_objects(&comparer, left, right)
    }
    fn comparer_compare_objects(
        &mut self,
        comparer: &Value,
        left: &Value,
        right: &Value,
    ) -> VmResult<i32> {
        if left == right {
            return Ok(0);
        }
        if matches!(left, Value::Null) || matches!(right, Value::Null) {
            return Ok((!matches!(left, Value::Null)).cmp(&!matches!(right, Value::Null)) as i32);
        }
        if self.value_type(left)? == TypeHandle::builtin(14)
            && self.value_type(right)? == TypeHandle::builtin(14)
        {
            let name = self.string_value(&get(self, comparer, CULTURE)?)?;
            return self.globalization_compare_named_strings(
                &String::from_utf16_lossy(&name),
                left,
                right,
            );
        }
        self.linq_compare(&TypeHandle::builtin(28), left, right, &Value::Null)
    }
    pub(crate) fn comparer_object_equal(&mut self, left: &Value, right: &Value) -> VmResult<bool> {
        if matches!(left, Value::Null) || matches!(right, Value::Null) {
            return Ok(left == right);
        }
        let method = ExternalMethod {
            owner: TypeHandle::builtin(28),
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
        let target = self.virtual_target(CallTarget::External(std::sync::Arc::new(method)), left)?;
        let actual = self.value_type(left)?;
        if matches!(&target,CallTarget::External(e) if e.owner==TypeHandle::builtin(28)) {
            if !actual.is_builtin() && !self.is_value_type(&actual)? {
                return Ok(left == right);
            }
            return self.intrinsic_equal(left, right);
        }
        let receiver = if matches!(target, CallTarget::Managed(_)) && self.is_value_type(&actual)? {
            Value::ByRef(ManagedByRef::Boxed(left.as_object()?))
        } else {
            left.clone()
        };
        Ok(self
            .invoke_target(target, vec![receiver, right.clone()])?
            .ok_or_else(|| invalid("Object.Equals returned void"))?
            .as_i32()?
            != 0)
    }
    pub(crate) fn comparer_virtual_hash(
        &mut self,
        value: &Value,
        declared: &TypeHandle,
    ) -> VmResult<Option<i32>> {
        let actual = self.value_type(value).unwrap_or_else(|_| declared.clone());
        let native = actual.is_builtin()
            && (family(&self.base_type_name(&actual)?).is_some()
                || self.base_type_name(&actual)? == "System.Security.PermissionSet");
        if actual.is_builtin() && !native {
            return Ok(None);
        }
        let receiver = if matches!(value, Value::Object(_)) {
            value.clone()
        } else {
            self.box_for_type(value.clone(), &actual)?
        };
        let method = ExternalMethod {
            owner: TypeHandle::builtin(28),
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
        let target = self.virtual_target(CallTarget::External(std::sync::Arc::new(method)), &receiver)?;
        let legacy_override = match &target {
            CallTarget::External(e) => {
                e.owner.is_builtin()
                    && (self.base_type_name(&e.owner)? == "System.Security.PermissionSet"
                        || reference_tuple::is_type_name(&self.base_type_name(&e.owner)?))
            }
            _ => false,
        };
        if !native && !legacy_override && !matches!(target, CallTarget::Managed(_)) {
            return Ok(None);
        }
        let receiver = if matches!(target, CallTarget::Managed(_)) && self.is_value_type(&actual)? {
            Value::ByRef(ManagedByRef::Boxed(receiver.as_object()?))
        } else {
            receiver
        };
        let mark = self.transient_roots.len();
        self.transient_roots.push(receiver.clone());
        let result = self
            .invoke_target(target, vec![receiver])
            .and_then(|value| {
                Ok(Some(
                    value
                        .ok_or_else(|| invalid("GetHashCode returned void"))?
                        .as_i32()?,
                ))
            });
        self.transient_roots.truncate(mark);
        result
    }
    fn comparer_delegate_hash(&self, value: &Value) -> Result<i32> {
        if matches!(value, Value::Null) {
            return Ok(0);
        }
        let ObjectData::Delegate { invocations, .. } = self.heap.get(value.as_object()?)? else {
            return Err(invalid("comparer field is not a delegate"));
        };
        // The numerical hash is host-specific; equal invocation lists must hash
        // equally even when separately allocated delegate objects compare equal.
        Ok(format!("{invocations:?}")
            .bytes()
            .fold(5381i32, |h, b| h.wrapping_mul(33) ^ (b as i32)))
    }
    pub(crate) fn comparers_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if let Some(result) = self.structural_comparers_call(e, args) {
            return Some(result);
        }
        if !e.owner.is_builtin() {
            return None;
        }
        let owner = self.base_type_name(&e.owner).ok()?;
        let direct = family(&owner).is_some() || matches!(owner.as_str(), NONGENERIC | IDENTITY);
        let actual = if e.signature.has_this {
            self.value_type(&self.deref(args.first()?).ok()?).ok()
        } else {
            None
        };
        let actual_base = actual
            .as_ref()
            .and_then(|ty| self.comparer_base(ty).transpose())
            .transpose();
        let actual_base = match actual_base {
            Ok(v) => v,
            Err(error) => return Some(Err(error.into())),
        };
        let actual_name = actual.as_ref().and_then(|ty| self.base_type_name(ty).ok());
        let native = actual.as_ref().is_some_and(|t| t.is_builtin())
            && (actual_base.is_some()
                || matches!(actual_name.as_deref(), Some(NONGENERIC | IDENTITY)));
        let interface = matches!(
            owner.as_str(),
            "System.Collections.IComparer"
                | "System.Collections.Generic.IComparer`1"
                | "System.Collections.IEqualityComparer"
                | "System.Collections.Generic.IEqualityComparer`1"
        );
        let serializable = owner == "System.Runtime.Serialization.ISerializable"
            && actual_name.as_deref() == Some(ENUM_EQUAL) && e.name == "GetObjectData";
        if !direct && !serializable
            && !(interface && (native || actual_base.is_some()))
            && !(owner == "System.Object"
                && native
                && matches!(e.name.as_str(), "Equals" | "GetHashCode"))
        {
            return None;
        }
        if owner == "System.Object"
            && (!e.signature.has_this
                || !matches!(
                    (e.name.as_str(), args.len()),
                    ("Equals", 2) | ("GetHashCode", 1)
                ))
        {
            return None;
        }
        if owner == "System.Object"
            && matches!(
                actual_name.as_deref(),
                Some(NONGENERIC | IDENTITY | "System.Collections.Generic.ComparisonComparer`1")
            )
        {
            return None;
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(args);
        let result =
            self.comparer_call_inner(e, args, &owner, actual.as_ref(), actual_base.as_ref());
        self.transient_roots.truncate(mark);
        Some(result)
    }
    fn comparer_call_inner(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        owner: &str,
        actual: Option<&TypeHandle>,
        base: Option<&(TypeHandle, bool)>,
    ) -> VmResult<Option<Value>> {
        let int = TypeHandle::builtin(8);
        let boolean = TypeHandle::builtin(2);
        let object = TypeHandle::builtin(28);
        let void = TypeHandle::builtin(1);
        if !e.signature.has_this {
            if owner == IDENTITY
                && e.name == "get_Instance"
                && self.comparer_signature(e, args, false, &[], &e.owner)
            {
                let key = field(&e.owner, DEFAULT);
                if let Some(value) = self.statics.get(&key) {
                    return Ok(Some(value.clone()));
                }
                let value = self.comparer_instance(IDENTITY, vec![], vec![])?;
                self.statics.insert(key, value.clone());
                return Ok(Some(value));
            }
            let Some(equal) = family(owner) else {
                return Err(unsupported(e));
            };
            if owner != if equal { EQUAL } else { ORDER } || e.owner.generic_args.len() != 1 {
                return Err(unsupported(e));
            }
            let element = e.owner.generic_args[0].clone();
            if e.name == "get_Default" && self.comparer_signature(e, args, false, &[], &e.owner) {
                return Ok(Some(self.comparer_default(&element, equal)?));
            }
            if e.name == "Create" {
                let mut function = self.builtin_type(if equal {
                    "System.Func`3"
                } else {
                    "System.Comparison`1"
                });
                function.generic_args = if equal {
                    (vec![element.clone(), element.clone(), boolean]).into()
                } else {
                    (vec![element.clone()]).into()
                };
                let mut params = vec![function];
                if equal {
                    let mut hash = self.builtin_type("System.Func`2");
                    hash.generic_args = (vec![element.clone(), int]).into();
                    params.push(hash);
                }
                if !self.comparer_signature(e, args, false, &params, &e.owner) {
                    return Err(unsupported(e));
                }
                if matches!(args[0], Value::Null) {
                    return Err(self.completion_parameter_error(
                        "System.ArgumentNullException",
                        if equal { "equals" } else { "comparison" },
                    ));
                }
                return Ok(Some(self.comparer_instance(
                    if equal {
                        "System.Collections.Generic.DelegateEqualityComparer`1"
                    } else {
                        "System.Collections.Generic.ComparisonComparer`1"
                    },
                    vec![element],
                    if equal {
                        vec![
                            (FUNCTION, args[0].clone()),
                            (HASH_FUNCTION, args[1].clone()),
                        ]
                    } else {
                        vec![(FUNCTION, args[0].clone())]
                    },
                )?));
            }
            return Err(unsupported(e));
        }
        let actual = actual.ok_or_else(|| unsupported(e))?;
        let actual_name = self.base_type_name(actual)?;
        if !self.type_assignable(actual, &e.owner)? {
            return Err(unsupported(e));
        }
        if actual_name == NONGENERIC {
            if e.name == ".ctor" {
                let culture = self.builtin_type("System.Globalization.CultureInfo");
                if !self.comparer_signature(e, args, true, &[culture], &void) {
                    return Err(unsupported(e));
                }
                if matches!(args[1], Value::Null) {
                    return Err(
                        self.completion_parameter_error("System.ArgumentNullException", "culture")
                    );
                }
                let name = self.global_culture_argument(&args[1])?;
                let text = Value::Object(self.string(&name)?);
                put(self, &args[0], CULTURE, text)?;
                return Ok(None);
            }
            if e.name == "Compare"
                && self.comparer_signature(e, args, true, &[object.clone(), object], &int)
            {
                return Ok(Some(Value::I32(
                    self.comparer_compare_objects(&args[0], &args[1], &args[2])?,
                )));
            }
            return Err(unsupported(e));
        }
        if actual_name == IDENTITY {
            let parameter = if owner == "System.Collections.Generic.IEqualityComparer`1"
                && e.owner.generic_args.len() == 1
            {
                e.owner.generic_args[0].clone()
            } else {
                object
            };
            if e.name == "Equals"
                && self.comparer_signature(
                    e,
                    args,
                    true,
                    &[parameter.clone(), parameter.clone()],
                    &boolean,
                )
            {
                return Ok(Some(Value::I32(i32::from(args[1] == args[2]))));
            }
            if e.name == "GetHashCode" && self.comparer_signature(e, args, true, &[parameter], &int)
            {
                return Ok(Some(Value::I32(match args[1] {
                    Value::Null => 0,
                    Value::Object(o) => (o.slot.wrapping_mul(0x9e37_79b9) ^ o.generation) as i32,
                    _ => return Err(unsupported(e)),
                })));
            }
            return Err(unsupported(e));
        }
        let (base, equal) = base.ok_or_else(|| unsupported(e))?;
        let equal = *equal;
        let element = self.comparer_element(base)?;
        if actual_name == ENUM_EQUAL && matches!(e.name.as_str(), ".ctor" | "GetObjectData") && args.len() == 3 {
            let info = self.builtin_type("System.Runtime.Serialization.SerializationInfo");
            let context = self.builtin_type("System.Runtime.Serialization.StreamingContext");
            if !self.comparer_signature(e, args, true, &[info, context], &void) {
                return Err(unsupported(e));
            }
            // Both the Mono player and CoreCLR constructors just call the base constructor.
            // The serialized type override preserves the legacy non-Int32 enum format.
            if e.name == "GetObjectData" && self.enum_storage_type(&element)? != Some(TypeHandle::builtin(8)) {
                let mut target = self.builtin_type("System.Collections.Generic.ObjectEqualityComparer`1");
                target.generic_args = vec![element].into();
                self.ser_update_type(args[1].as_object()?, &target)?;
            }
            return Ok(None);
        }
        if e.name == ".ctor" && self.comparer_signature(e, args, true, &[], &void) {
            return Ok(None);
        }
        if owner == "System.Object" {
            let delegate = actual_name == "System.Collections.Generic.DelegateEqualityComparer`1";
            if e.name == "Equals" && self.comparer_signature(e, args, true, &[object], &boolean) {
                let same = !matches!(args[1], Value::Null) && self.value_type(&args[1])? == *actual;
                let value = if same && delegate {
                    let (a, b) = (
                        get(self, &args[0], FUNCTION)?,
                        get(self, &args[1], FUNCTION)?,
                    );
                    let (h, j) = (
                        get(self, &args[0], HASH_FUNCTION)?,
                        get(self, &args[1], HASH_FUNCTION)?,
                    );
                    self.intrinsic_equal(&a, &b)? && self.intrinsic_equal(&h, &j)?
                } else {
                    same
                };
                return Ok(Some(Value::I32(i32::from(value))));
            }
            if e.name == "GetHashCode" && self.comparer_signature(e, args, true, &[], &int) {
                let hash = if delegate {
                    self.comparer_delegate_hash(&get(self, &args[0], FUNCTION)?)?
                        .wrapping_mul(31)
                        ^ self.comparer_delegate_hash(&get(self, &args[0], HASH_FUNCTION)?)?
                } else {
                    self.type_name(actual)?
                        .bytes()
                        .fold(5381i32, |h, b| h.wrapping_mul(33) ^ b as i32)
                };
                return Ok(Some(Value::I32(hash)));
            }
            return Err(unsupported(e));
        }
        let count = match (equal, e.name.as_str()) {
            (false, "Compare") | (true, "Equals") => 2,
            (true, "GetHashCode") => 1,
            _ => return Err(unsupported(e)),
        };
        let nongeneric = matches!(
            owner,
            "System.Collections.IComparer" | "System.Collections.IEqualityComparer"
        );
        let parameter = if nongeneric {
            object
        } else if matches!(
            owner,
            "System.Collections.Generic.IComparer`1"
                | "System.Collections.Generic.IEqualityComparer`1"
        ) && e.owner.generic_args.len() == 1
        {
            e.owner.generic_args[0].clone()
        } else {
            element.clone()
        };
        let returned = if equal && count == 2 { boolean } else { int };
        if !self.comparer_signature(e, args, true, &vec![parameter; count], &returned)
            || !self.type_assignable(actual, &e.owner)?
        {
            return Err(unsupported(e));
        }
        let mut operands = args[1..].to_vec();
        if nongeneric {
            if equal && count == 2 && operands[0] == operands[1] {
                return Ok(Some(Value::I32(1)));
            }
            if count == 1 && matches!(operands[0], Value::Null) {
                return Ok(Some(Value::I32(0)));
            }
            if count == 2
                && (matches!(operands[0], Value::Null) || matches!(operands[1], Value::Null))
            {
                return Ok(Some(Value::I32(if equal {
                    0
                } else {
                    (!matches!(operands[0], Value::Null)).cmp(&!matches!(operands[1], Value::Null))
                        as i32
                })));
            }
            for value in &mut operands {
                let actual = self.value_type(value)?;
                if !self.type_assignable(&actual, &element)?
                    && self.nullable_inner(&element)?.as_ref() != Some(&actual)
                {
                    return Err(managed(
                        "System.ArgumentException",
                        "comparer argument has incompatible type",
                    )
                    .into());
                }
                *value = self.unbox_for_type(value.clone(), &element).map_err(|_| {
                    managed(
                        "System.ArgumentException",
                        "comparer argument has incompatible type",
                    )
                })?;
            }
        }
        if !actual.is_builtin() {
            return self.linq_interface(
                args[0].clone(),
                if equal { EQUAL } else { ORDER },
                vec![element],
                &e.name,
                vec![TypeSig::Var(0); count],
                if equal && count == 2 {
                    TypeSig::Bool
                } else {
                    TypeSig::I4
                },
                &operands,
            );
        }
        if matches!(
            actual_name.as_str(),
            "System.Collections.Generic.ComparisonComparer`1"
                | "System.Collections.Generic.DelegateEqualityComparer`1"
        ) {
            let callback = get(
                self,
                &args[0],
                if count == 1 { HASH_FUNCTION } else { FUNCTION },
            )?;
            if matches!(callback, Value::Null) {
                return Err(managed(
                    "System.NotSupportedException",
                    "no hash delegate was supplied",
                )
                .into());
            }
            return self.linq_delegate(callback, &operands).map(Some);
        }
        let value = if !equal {
            self.linq_compare(&element, &operands[0], &operands[1], &Value::Null)?
        } else if count == 2 {
            i32::from(self.linq_equal(&element, &operands[0], &operands[1], &Value::Null)?)
        } else {
            self.linq_hash(&element, &operands[0], &Value::Null)?
        };
        Ok(Some(Value::I32(value)))
    }
}
