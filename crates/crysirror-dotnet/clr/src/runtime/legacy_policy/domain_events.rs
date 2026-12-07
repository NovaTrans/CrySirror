//! Notifications observe assemblies already committed to this managed domain.
//! A subscription owns a CLR multicast delegate, including its captured targets.
use super::*;

pub(super) const ARGS: &str = "System.AssemblyLoadEventArgs";
const HANDLER: &str = "System.AssemblyLoadEventHandler";
const SUBSCRIBERS: u32 = 0xfd31_7011;
const LOADED: u32 = 0xfd31_7012;

pub(super) fn loaded_assemblies(vm: &mut Runtime) -> VmResult<Value> {
    let ids: Vec<_> = vm.assemblies().map(|(id, _)| id).collect();
    let mut objects = Vec::with_capacity(ids.len());
    for id in ids {
        objects.push(vm.resource_assembly_object(id)?);
    }
    let ty = vm.builtin_type("System.Reflection.Assembly");
    Ok(Value::Object(vm.make_array(ty, objects)?))
}

pub(super) fn subscribe(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> VmResult<Option<Value>> {
    if current_domain(vm)? != args[0] {
        return Err(unsupported(e));
    }
    if !matches!(args[1], Value::Null) {
        let ty = vm.builtin_type(HANDLER);
        if !matches!(vm.heap.get(args[1].as_object()?)?, ObjectData::Delegate { ty: actual, .. } if actual == &ty)
        {
            return Err(invalid("AssemblyLoad requires an AssemblyLoadEventHandler").into());
        }
    }
    let previous = get(vm, &args[0], SUBSCRIBERS)?.unwrap_or(Value::Null);
    let mut op = e.clone();
    op.name = if e.name == "add_AssemblyLoad" {
        "Combine"
    } else {
        "Remove"
    }
    .into();
    op.signature.has_this = false;
    let next = vm
        .delegate_call(&op, &[previous, args[1].clone()])?
        .ok_or_else(|| invalid("delegate combination returned void"))?;
    set(vm, &args[0], SUBSCRIBERS, next)?;
    Ok(None)
}

pub(super) fn event_args(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    params: &[&str],
    ret: &str,
) -> VmResult<Option<Value>> {
    match (e.name.as_str(), e.signature.has_this, params, ret) {
        (".ctor", true, ["System.Reflection.Assembly"], "System.Void") => {
            set(vm, &args[0], LOADED, args[1].clone())?;
            Ok(None)
        }
        ("get_LoadedAssembly", true, [], "System.Reflection.Assembly") => {
            Ok(Some(get(vm, &args[0], LOADED)?.unwrap_or(Value::Null)))
        }
        _ => Err(unsupported(e)),
    }
}

impl Runtime {
    pub(in crate::runtime) fn notify_host_assembly_loaded(&mut self, id: usize) -> Result<()> {
        // A public host load can also occur reentrantly from a binding.
        let top = self.frames.is_empty();
        if top {
            self.reset_step_budget();
        }
        let result = notify_assembly_loaded(self, id).map_err(|e| self.public_error(e));
        if top {
            self.pending_exception = None;
        }
        result
    }
}

pub(in crate::runtime) fn notify_assembly_loaded(vm: &mut Runtime, id: usize) -> VmResult<()> {
    let Some(token) = vm.builtins.get(DOMAIN).copied() else {
        return Ok(());
    };
    let key = FieldHandle::new(usize::MAX, CURRENT_DOMAIN, TypeHandle::builtin(token));
    let Some(domain) = vm.statics.get(&key).cloned() else {
        return Ok(());
    };
    let Some(delegate) = get(vm, &domain, SUBSCRIBERS)? else {
        return Ok(());
    };
    if matches!(delegate, Value::Null) {
        return Ok(());
    }
    let assembly = vm.resource_assembly_object(id)?;
    let ty = vm.builtin_type(ARGS);
    let args = Value::Object(vm.new_object(&ty)?);
    let _root = vm.heap.root(args.as_object()?)?;
    set(vm, &args, LOADED, assembly)?;
    vm.async_invoke_delegate(delegate, vec![domain, args])?;
    Ok(())
}
