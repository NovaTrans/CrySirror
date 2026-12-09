//! Structural and culture-capturing nongeneric comparer families.
//! Every callback goes through its real interface or virtual slot. Cached
//! instances and captured cultures are ordinary traced managed values.
use super::*;

const FACTORY: &str = "System.Collections.StructuralComparisons";
const STRUCTURAL_ORDER: &str = "System.Collections.StructuralComparer";
const STRUCTURAL_EQUAL: &str = "System.Collections.StructuralEqualityComparer";
const IGNORE_ORDER: &str = "System.Collections.CaseInsensitiveComparer";
const IGNORE_HASH: &str = "System.Collections.CaseInsensitiveHashCodeProvider";
const SCOPE_DEPTH: u32 = 0xfa12_0020;

pub(crate) struct ComparerScope {
    inherited: (u64, FieldHandle, i32),
    thread: u64,
    key: FieldHandle,
    previous: i32,
}

fn family(name: &str) -> bool {
    matches!(name, STRUCTURAL_ORDER | STRUCTURAL_EQUAL | IGNORE_ORDER | IGNORE_HASH)
}

pub(super) fn parents(
    name: &str,
    ty: &TypeHandle,
) -> Option<Vec<(&'static str, Vec<TypeHandle>)>> {
    let interface = match name {
        STRUCTURAL_ORDER | IGNORE_ORDER => "System.Collections.IComparer",
        STRUCTURAL_EQUAL => "System.Collections.IEqualityComparer",
        IGNORE_HASH => "System.Collections.IHashCodeProvider",
        _ => {
            if name.strip_prefix("System.Tuple`").and_then(|n| n.parse::<usize>().ok())
                .is_some_and(|n| (1..=8).contains(&n) && n == ty.generic_args.len()) {
                return Some(vec![
                    ("System.Collections.IStructuralComparable", vec![]),
                    ("System.Collections.IStructuralEquatable", vec![]),
                    ("System.IComparable", vec![]),
                    ("System.ITupleInternal", vec![]),
                    ("System.Runtime.CompilerServices.ITuple", vec![]),
                ]);
            }
            let arity = if name == "System.ValueTuple" {
                Some(0)
            } else {
                name.strip_prefix("System.ValueTuple`")
                    .and_then(|n| n.parse::<usize>().ok())
                    .filter(|n| (1..=8).contains(n))
            };
            if arity != Some(ty.generic_args.len()) {
                return None;
            }
            return Some(vec![
                ("System.Collections.IStructuralComparable", vec![]),
                ("System.Collections.IStructuralEquatable", vec![]),
                ("System.IComparable", vec![]),
                ("System.IComparable`1", vec![ty.clone()]),
                ("System.IEquatable`1", vec![ty.clone()]),
                ("System.Runtime.CompilerServices.ITuple", vec![]),
                ("System.IValueTupleInternal", vec![]),
            ]);
        }
    };
    Some(vec![(interface, vec![])])
}

impl Runtime {
    pub(crate) fn comparer_scope_enter(&mut self) -> Result<ComparerScope> {
        let owner = self.builtin_type("UnityClr.StructuralComparison");
        let key = field(&owner, SCOPE_DEPTH);
        let thread = self.thread_id;
        let previous = self.thread_statics.get(&thread).and_then(|values| values.get(&key))
            .map(Value::as_i32).transpose()?.unwrap_or(0);
        // The array/interface dispatch path has substantially larger native
        // frames than expression evaluation, especially in debug builds.
        // A separate conservative cap prevents host stack exhaustion even
        // when the embedder disables instruction limits or raises max_frames.
        if previous >= 12 {
            return Err(Error::ResourceLimit("structural comparer native callback depth exceeds 12".into()));
        }
        // The common scope still accounts for managed frames and other
        // interpreter callbacks against max_frames. Only this new family's
        // own nesting contributes to its additional twelve-scope hard cap.
        let inherited = self.reflection_interpreted_enter()?;
        self.thread_statics.entry(thread).or_default().insert(key.clone(), Value::I32(previous + 1));
        Ok(ComparerScope { inherited, thread, key, previous })
    }

    pub(crate) fn comparer_scope_exit(&mut self, state: ComparerScope) {
        if state.previous == 0 {
            self.thread_statics.entry(state.thread).or_default().remove(&state.key);
        } else {
            self.thread_statics.entry(state.thread).or_default().insert(state.key, Value::I32(state.previous));
        }
        self.reflection_interpreted_exit(state.inherited);
    }
    pub(crate) fn comparer_work(&mut self) -> VmResult<()> {
        self.steps = self.steps.checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("comparer execution budget overflow".into()))?;
        if self.config.max_steps.is_some_and(|limit| self.steps > limit) {
            return Err(Error::ResourceLimit("comparer exhausted the execution budget".into()).into());
        }
        self.thread_safepoint()?;
        Ok(())
    }
    fn structural_comparer_base(&mut self, ty: &TypeHandle) -> Result<Option<String>> {
        let mut current = ty.clone();
        let mut seen = HashSet::default();
        loop {
            if current.is_builtin() {
                let name = self.base_type_name(&current)?;
                return Ok(family(&name).then_some((name).into()));
            }
            if !seen.insert(current.clone()) || seen.len() > 128 {
                return Err(Error::TypeLoad("cyclic comparer inheritance".into()));
            }
            let Some(token) = self.assembly(current.assembly)?.type_def(current.token)?.extends else {
                return Ok(None);
            };
            current = self.resolve_type(current.assembly, token, &current.generic_args, &[])?;
        }
    }

    pub(super) fn structural_comparers_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin() { return None; }
        let owner = self.base_type_name(&e.owner).ok()?;
        let direct = owner == FACTORY || family(&owner);
        let interface = matches!(owner.as_str(), "System.Collections.IComparer"
            | "System.Collections.IEqualityComparer" | "System.Collections.IHashCodeProvider");
        if !direct && !interface { return None; }
        let actual = if e.signature.has_this {
            args.first().and_then(|v| self.deref(v).ok()).and_then(|v| self.value_type(&v).ok())
        } else { None };
        let base = match actual.as_ref().map(|t| self.structural_comparer_base(t)).transpose() {
            Ok(base) => base.flatten(),
            Err(error) => return Some(Err(error.into())),
        };
        if !direct && base.is_none() { return None; }
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(args);
        let result = self.structural_comparer_call_inner(e, args, &owner, actual.as_ref(), base.as_deref());
        self.transient_roots.truncate(mark);
        Some(result)
    }

    fn structural_comparer_call_inner(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        owner: &str,
        actual: Option<&TypeHandle>,
        base: Option<&str>,
    ) -> VmResult<Option<Value>> {
        if !e.owner.generic_args.is_empty() { return Err(unsupported(e)); }
        let object = TypeHandle::builtin(28);
        let int = TypeHandle::builtin(8);
        let boolean = TypeHandle::builtin(2);
        if !e.signature.has_this {
            if owner == FACTORY {
                let (name, interface) = match e.name.as_str() {
                    "get_StructuralComparer" => (STRUCTURAL_ORDER, "System.Collections.IComparer"),
                    "get_StructuralEqualityComparer" => (STRUCTURAL_EQUAL, "System.Collections.IEqualityComparer"),
                    _ => return Err(unsupported(e)),
                };
                let result = self.builtin_type(interface);
                if !self.comparer_signature(e, args, false, &[], &result) { return Err(unsupported(e)); }
                let ty = self.builtin_type(name);
                let key = field(&ty, DEFAULT);
                if let Some(value) = self.statics.get(&key) { return Ok(Some(value.clone())); }
                let value = self.comparer_instance(name, vec![], vec![])?;
                self.statics.insert(key, value.clone());
                return Ok(Some(value));
            }
            if !matches!(owner, IGNORE_ORDER | IGNORE_HASH)
                || !matches!(e.name.as_str(), "get_Default" | "get_DefaultInvariant")
                || !self.comparer_signature(e, args, false, &[], &e.owner)
            { return Err(unsupported(e)); }
            let invariant = e.name == "get_DefaultInvariant";
            let key = field(&e.owner, DEFAULT_INVARIANT);
            if invariant {
                if let Some(value) = self.statics.get(&key) { return Ok(Some(value.clone())); }
            }
            let name = if invariant { String::new() } else { self.globalization_current_name(false)? };
            let culture = Value::Object(self.string(&name)?);
            self.transient_roots.push(culture.clone());
            let value = self.comparer_instance(owner, vec![], vec![(CULTURE, culture)])?;
            if invariant { self.statics.insert(key, value.clone()); }
            return Ok(Some(value));
        }
        let actual = actual.ok_or_else(|| unsupported(e))?;
        let base = base.ok_or_else(|| unsupported(e))?;
        if e.name == ".ctor" && owner != base { return Err(unsupported(e)); }
        if matches!(base, STRUCTURAL_ORDER | STRUCTURAL_EQUAL) && e.name == ".ctor"
            && self.comparer_signature(e, args, true, &[], &TypeHandle::builtin(1)) {
            if !self.type_assignable(actual, &e.owner)? { return Err(unsupported(e)); }
            return Ok(None);
        }
        if matches!(base, IGNORE_ORDER | IGNORE_HASH) && e.name == ".ctor" {
            let culture_type = self.builtin_type("System.Globalization.CultureInfo");
            let explicit = self.comparer_signature(e, args, true, &[culture_type], &TypeHandle::builtin(1));
            if !explicit && !self.comparer_signature(e, args, true, &[], &TypeHandle::builtin(1)) {
                return Err(unsupported(e));
            }
            if !self.type_assignable(actual, &e.owner)? { return Err(unsupported(e)); }
            let name = if explicit {
                if matches!(args[1], Value::Null) {
                    return Err(self.completion_parameter_error("System.ArgumentNullException", "culture"));
                }
                self.global_culture_argument(&args[1])?
            } else { self.globalization_current_name(false)? };
            let culture = Value::Object(self.string(&name)?);
            put(self, &args[0], CULTURE, culture)?;
            return Ok(None);
        }
        let compare = matches!(base, STRUCTURAL_ORDER | IGNORE_ORDER);
        let hash = matches!(base, STRUCTURAL_EQUAL | IGNORE_HASH) && e.name == "GetHashCode";
        let name = if compare { "Compare" } else if hash { "GetHashCode" } else { "Equals" };
        let count = if hash { 1 } else { 2 };
        if e.name != name || base == IGNORE_HASH && !hash
            || !self.comparer_signature(e, args, true, &vec![object; count], if compare || hash { &int } else { &boolean })
        { return Err(unsupported(e)); }
        if !self.type_assignable(actual, &e.owner)? { return Err(unsupported(e)); }
        self.comparer_work()?;
        let value = if base == IGNORE_ORDER {
            if self.value_type(&args[1]).ok() == Some(TypeHandle::builtin(14))
                && self.value_type(&args[2]).ok() == Some(TypeHandle::builtin(14)) {
                let culture = self.string_value(&get(self, &args[0], CULTURE)?)?;
                self.globalization_compare_named_ignore_case_strings(&String::from_utf16_lossy(&culture), &args[1], &args[2])?
            } else {
                self.comparer_compare_default_objects(&args[1], &args[2])?
            }
        } else if base == IGNORE_HASH {
            if matches!(args[1], Value::Null) {
                return Err(self.completion_parameter_error("System.ArgumentNullException", "obj"));
            }
            let ty = self.value_type(&args[1])?;
            if ty == TypeHandle::builtin(14) {
                let culture = self.string_value(&get(self, &args[0], CULTURE)?)?;
                self.globalization_hash_named_ignore_case_string(&String::from_utf16_lossy(&culture), &args[1])?
            } else { self.modern_hash(&args[1], &ty)? }
        } else {
            // Intrinsic-to-intrinsic recursion does not create managed frames.
            // Share the interpreter's bounded callback scope and always unwind
            // it, including quota failures and user exceptions.
            let state = self.comparer_scope_enter()?;
            let result = self.structural_comparer_operation(&args[0], &args[1..], compare, hash);
            self.comparer_scope_exit(state);
            result?
        };
        Ok(Some(Value::I32(value)))
    }

    fn structural_comparer_operation(
        &mut self,
        comparer: &Value,
        args: &[Value],
        compare: bool,
        hash: bool,
    ) -> VmResult<i32> {
        let left = &args[0];
        if matches!(left, Value::Null) {
            return Ok(if hash { 0 } else if compare { -i32::from(!matches!(args[1], Value::Null)) }
                else { i32::from(matches!(args[1], Value::Null)) });
        }
        if compare && matches!(args[1], Value::Null) { return Ok(1); }
        let interface_name = if compare { "System.Collections.IStructuralComparable" }
            else { "System.Collections.IStructuralEquatable" };
        let interface = self.builtin_type(interface_name);
        let actual = self.value_type(left)?;
        if self.type_assignable(&actual, &interface)? {
            let comparer_type = self.builtin_type(if compare { "System.Collections.IComparer" }
                else { "System.Collections.IEqualityComparer" });
            let mut params = if hash { vec![] } else { vec![TypeSig::Object] };
            params.push(TypeSig::Class(comparer_type.token));
            let mut operands = if hash { vec![] } else { vec![args[1].clone()] };
            operands.push(comparer.clone());
            return Ok(self.linq_interface(left.clone(), interface_name, vec![],
                if compare { "CompareTo" } else if hash { "GetHashCode" } else { "Equals" },
                params, if compare || hash { TypeSig::I4 } else { TypeSig::Bool }, &operands)?
                .ok_or_else(|| invalid("structural interface returned void"))?.as_i32()?);
        }
        if hash { self.modern_hash(left, &actual) }
        else if compare { self.comparer_compare_default_objects(left, &args[1]) }
        else { Ok(i32::from(self.comparer_object_equal(left, &args[1])?)) }
    }
}
