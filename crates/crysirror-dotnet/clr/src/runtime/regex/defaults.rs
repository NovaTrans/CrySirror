//! The Regex beforefieldinit initializer owns one timeout snapshot per domain.
//! Explicit-timeout constructors need not read that snapshot; the runner's
//! InfiniteMatchTimeout field access still initializes Regex before matching.
use super::*;

const DEFAULT: u32 = 0xfbb0_001b;
const CONFIG_KEY: &str = "REGEX_DEFAULT_MATCH_TIMEOUT";

pub(super) fn get(vm: &mut Runtime) -> VmResult<i64> {
    let ty = vm.builtin_type(REGEX);
    ensure_initialized(vm, &ty)?;
    let value = vm
        .statics
        .get(&field(&ty, DEFAULT))
        .ok_or_else(|| invalid("Regex default timeout was not initialized"))?;
    Ok(vm.timespan_ticks(value)?)
}

fn initialize(vm: &mut Runtime, ty: &TypeHandle) -> VmResult<()> {
    let infinite = vm.time_value("System.TimeSpan", -10_000, 0, 0);
    vm.statics.insert(field(ty, INFINITE), infinite);
    // A reentrant call from invalid-value formatting observes the zeroed
    // s_defaultMatchTimeout while its initializer has not returned yet.
    let zero = vm.time_value("System.TimeSpan", 0, 0, 0);
    vm.statics.insert(field(ty, DEFAULT), zero);
    let configured = app_context::get_data(vm, &CONFIG_KEY.encode_utf16().collect::<Vec<_>>())?;
    let mark = vm.transient_roots.len();
    vm.transient_roots.push(configured.clone());
    let result = (|| {
        let ticks = if matches!(configured, Value::Null) {
            -10_000
        } else {
            let time_span = vm.builtin_type("System.TimeSpan");
            if vm.value_type(&configured)? != time_span {
                let text = format_configured(vm, &configured)?;
                return Err(managed(
                    "System.InvalidCastException",
                    &invalid_message(&String::from_utf16_lossy(&text)),
                )
                .into());
            }
            let ticks = vm.timespan_ticks(&configured)?;
            if validate_timeout_ticks(ticks).is_err() {
                let text = format_configured(vm, &configured)?;
                let parameter = invalid_message(&String::from_utf16_lossy(&text));
                return Err(vm.reflection_instantiation_error(
                    "System.ArgumentOutOfRangeException",
                    "Specified argument was out of the range of valid values.",
                    Some(&parameter),
                ));
            }
            ticks
        };
        let value = vm.time_value("System.TimeSpan", ticks, 0, 0);
        vm.statics.insert(field(ty, DEFAULT), value);
        Ok(())
    })();
    vm.transient_roots.truncate(mark);
    result
}

fn format_configured(vm: &mut Runtime, value: &Value) -> VmResult<Vec<u16>> {
    let ty = vm.value_type(value)?;
    if ty.is_builtin() {
        return vm.intrinsic_text(value, true);
    }
    // SR.Format uses composite formatting. Guest IFormattable implementations
    // take precedence over object.ToString, including boxed guest structs.
    let formattable = vm.builtin_type("System.IFormattable");
    let formatted = if vm.type_assignable(&ty, &formattable)? {
        let provider = vm.builtin_type("System.IFormatProvider");
        vm.async_interface_call(
            value.clone(),
            formattable,
            "ToString",
            &[TypeHandle::builtin(14), provider],
            TypeHandle::builtin(14),
            &[Value::Null, Value::Null],
        )?
    } else {
        let object = TypeHandle::builtin(28);
        vm.async_interface_call(
            value.clone(),
            object,
            "ToString",
            &[],
            TypeHandle::builtin(14),
            &[],
        )?
    };
    match formatted {
        Some(Value::Null) => Ok(vec![]),
        Some(value) => Ok(vm.string_value(&value)?),
        None => Err(invalid("default timeout formatter returned void").into()),
    }
}

fn invalid_message(value: &str) -> String {
    format!(
        "AppDomain data '{CONFIG_KEY}' contains the invalid value or object '{value}' for specifying a default matching timeout for {REGEX}."
    )
}

pub(super) fn ensure_initialized(vm: &mut Runtime, ty: &TypeHandle) -> VmResult<()> {
    if !ty.is_builtin() || vm.base_type_name(ty)? != REGEX {
        return Ok(());
    }
    let thread_id = vm.thread_id;
    loop {
        match vm.type_init.get(ty).cloned() {
            Some(TypeInit::Ready) => return Ok(()),
            Some(TypeInit::Running(owner)) if owner == thread_id => return Ok(()),
            Some(TypeInit::Failed(error)) => return Err(error),
            Some(TypeInit::Running(owner)) => {
                // Use the domain's existing initializer dependency graph,
                // including the ordinary CLR same-thread/cycle escape rule.
                let mut at = owner;
                let mut seen = HashSet::default();
                while seen.insert(at) {
                    if at == thread_id {
                        return Ok(());
                    }
                    let Some((waiting_type, next)) = vm.type_init_waits.get(&at).cloned() else {
                        break;
                    };
                    if !matches!(vm.type_init.get(&waiting_type), Some(TypeInit::Running(owner)) if *owner == next)
                    {
                        break;
                    }
                    at = next;
                }
                vm.type_init_waits.insert(thread_id, (ty.clone(), owner));
                let waited = vm.thread_park(Some(std::time::Duration::from_millis(1)));
                vm.type_init_waits.remove(&thread_id);
                waited?;
            }
            None => break,
        }
    }
    vm.type_init
        .insert(ty.clone(), TypeInit::Running(thread_id));
    let result = match initialize(vm, ty) {
        Ok(()) => Ok(()),
        Err(error) => match vm.normalize_trap(error) {
            Trap::Exception(inner) => (|| {
                let _inner = vm.heap.root(inner)?;
                let wrapper = vm.builtin_type("System.TypeInitializationException");
                let object = vm.heap.allocate(ObjectData::Exception {
                    ty: wrapper,
                    message: format!("The type initializer for '{REGEX}' threw an exception."),
                    inner: Some(inner),
                    stack_trace: Vec::new(),
                })?;
                Err(Trap::Exception(object))
            })(),
            other => Err(other),
        },
    };
    vm.type_init.insert(
        ty.clone(),
        match &result {
            Ok(()) => TypeInit::Ready,
            Err(error) => TypeInit::Failed(error.clone()),
        },
    );
    vm.type_init_waits
        .retain(|_, (waiting_type, _)| waiting_type != ty);
    vm.thread_notify();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn configure(vm: &mut Runtime, value: Value) {
        let owner = vm.builtin_type("System.AppContext");
        let method = ExternalMethod {
            owner,
            name: "SetData".into(),
            signature: MethodSig {
                has_this: false,
                explicit_this: false,
                calling_convention: 0,
                generic_arity: 0,
                return_type: TypeSig::Void,
                params: vec![TypeSig::String, TypeSig::Object],
                sentinel: None,
            },
            assembly: usize::MAX,
            method_args: vec![],
            method_token: None,
        };
        let name = Value::Object(vm.string(CONFIG_KEY).unwrap());
        app_context::call(vm, &method, &[name, value])
            .unwrap()
            .unwrap();
    }

    fn duration(vm: &mut Runtime, ticks: i64) -> Value {
        let value = vm.time_value("System.TimeSpan", ticks, 0, 0);
        let ty = vm.builtin_type("System.TimeSpan");
        vm.box_for_type(value, &ty).unwrap()
    }

    #[test]
    fn regex_default_timeout_snapshots_are_domain_local_and_release_configured_box() {
        let mut left = Runtime::new();
        let first = duration(&mut left, 1234567);
        configure(&mut left, first.clone());
        assert_eq!(get(&mut left).unwrap(), 1234567);

        let mut right = Runtime::new();
        let second = duration(&mut right, 7654321);
        configure(&mut right, second);
        assert_eq!(get(&mut right).unwrap(), 7654321);

        configure(&mut left, Value::Null);
        left.transient_roots.clear();
        left.collect_garbage().unwrap();
        assert!(!left.heap.is_live(first.as_object().unwrap()));
        assert_eq!(get(&mut left).unwrap(), 1234567);
        assert_eq!(get(&mut right).unwrap(), 7654321);
    }

    #[test]
    fn regex_failed_initializer_is_rooted_and_does_not_poison_another_domain() {
        let mut failed = Runtime::new();
        let bad = Value::Object(failed.string("not a TimeSpan").unwrap());
        configure(&mut failed, bad.clone());
        let Trap::Exception(first) = get(&mut failed).unwrap_err() else {
            panic!("expected managed TypeInitializationException")
        };
        let (ty, _, inner, _) = failed.exception_details(first).unwrap();
        assert_eq!(
            failed.base_type_name(&ty).unwrap(),
            "System.TypeInitializationException"
        );
        let inner = inner.unwrap();
        configure(&mut failed, Value::Null);
        failed.transient_roots.clear();
        failed.collect_garbage().unwrap();
        assert!(!failed.heap.is_live(bad.as_object().unwrap()));
        assert!(failed.heap.is_live(first));
        assert!(failed.heap.is_live(inner));
        assert!(matches!(get(&mut failed), Err(Trap::Exception(next)) if next == first));
        let mut clean = Runtime::new();
        assert_eq!(get(&mut clean).unwrap(), -10_000);
    }
}
