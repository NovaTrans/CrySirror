// SPDX-License-Identifier: MPL-2.0
//! Bind a closed Func<TResult> to a registered zero-argument method. Native
//! code and MethodInfo pointers remain guest values. The receiver is a traced
//! reference, including when its only remaining reference is the delegate.
use super::*;
use crate::{RuntimeMetadata, burst_delegate, code};

impl ManagedObjects {
    pub(crate) fn link_delegate(
        &mut self,
        vm: &mut ImageRuntime,
        types: &RegisteredTypes,
        metadata: &RuntimeMetadata,
        va: u64,
        class_slot: u32,
        ctor_slot: u32,
        target_slot: u32,
    ) -> Result<Option<MethodHandle>> {
        let identity = RuntimeMetadata::describe(types, class_slot)?;
        let UsageIdentity::GenericClass {
            type_def,
            arguments,
        } = &identity
        else {
            return Ok(None);
        };
        let (image,_,_,_)=types.metadata.layout_owner(*type_def)?;
        let (_, multicast)=types.metadata.by_value_type_index("mscorlib","System","MulticastDelegate")?;
        if types.metadata.parent_type(*type_def)?!=multicast{return Ok(None)}
        let UsageIdentity::Method {
            method_def,
            class_arguments,
            method_arguments,
        } = RuntimeMetadata::describe(types, ctor_slot)?
        else {
            return Ok(None);
        };
        let ctor = types.method_definition(method_def)?;
        if ctor.name != ".ctor" {
            return Ok(None);
        }
        let (_, obj) = types
            .metadata
            .by_value_type_index("mscorlib", "System", "Object")?;
        let (_, intptr) = types
            .metadata
            .by_value_type_index("mscorlib", "System", "IntPtr")?;
        let (_, void) = types
            .metadata
            .by_value_type_index("mscorlib", "System", "Void")?;
        let (_, multicast) =
            types
                .metadata
                .by_value_type_index("mscorlib", "System", "MulticastDelegate")?;
        ensure!(
            ctor.owner == *type_def
                && &class_arguments == arguments
                && method_arguments.is_empty()
                && ctor.parameters == [obj, intptr]
                && ctor.return_type == void
                && ctor.flags & 0x1c10 == 0x1800
                && types.metadata.parent_type(*type_def)? == multicast,
            "invalid delegate constructor signature"
        );
        let module = code::module_table(&types.pe, types.arch, image)?;
        let table = burst_delegate::generic_table(&types.metadata, types, module)?;
        let base = types.pe.image_base();
        let rva = u32::try_from(
            va.checked_sub(base)
                .context("delegate entry outside image")?,
        )?;
        burst_delegate::check_generic_target(types, table, ctor_slot, rva)?;
        let UsageIdentity::Method {
            method_def,
            class_arguments,
            method_arguments,
        } = RuntimeMetadata::describe(types, target_slot)?
        else {
            bail!("invalid delegate target")
        };
        let target = types.method_definition(method_def)?;
        let parameters=types.metadata.generic_parameter_range(*type_def,false)?;
        let substituted=|idx:u32| -> Result<(u64,u32)> {
            let (payload,bits)=crate::types::type_row(&types.pe,types.table,idx)?;
            if bits>>16==0x13 {
                let p=usize::try_from(payload)?;
                ensure!(parameters.contains(&p),"foreign delegate type parameter");
                let arg=arguments.get(p-parameters.start).context("missing delegate type argument")?;
                let (v,b)=crate::types::type_row(&types.pe,types.table,*arg)?;
                Ok((v,b>>16))
            } else {Ok((payload,bits>>16))}
        };
        let invokes=types.metadata.owner_methods(*type_def)?.map(|i|types.method_definition(i as u32)).collect::<Result<Vec<_>>>()?;
        let invoke=invokes.iter().find(|m|m.name=="Invoke").context("missing delegate Invoke")?;
        ensure!(parameters.len()==arguments.len() && target.parameters.len()==invoke.parameters.len() && target.flags&0x400==0 && class_arguments.is_empty() && method_arguments.is_empty() && substituted(invoke.return_type)?==substituted(target.return_type)?,"incompatible delegate target");
        for (&formal,&actual) in invoke.parameters.iter().zip(&target.parameters){ensure!(substituted(formal)?==substituted(actual)?,"incompatible delegate parameter")}
        let is_static = target.flags & 16 != 0;
        let target_type = FieldTarget::read(types, types.metadata.definition_byval(target.owner)?)?;
        let module = code::module_table(&types.pe, types.arch, target.image)?;
        let (entry, _) = code::method_body(&types.pe, module, target.image, target.token)?;
        let metadata = metadata.clone();
        let method = self.delegate_binding(
            vm,
            types,
            identity,
            rva,
            entry,
            target_type,
            is_static,
            move || {
                metadata
                    .resolved_slot(target_slot)
                    .ok_or_else(|| clr::Error::Host("unresolved delegate MethodInfo".into()))
            },
        )?;
        Ok(Some(method))
    }

    pub(super) fn delegate_binding(
        &self,
        vm: &mut ImageRuntime,
        types: &RegisteredTypes,
        identity: UsageIdentity,
        rva: u32,
        entry: u32,
        target_type: FieldTarget,
        is_static: bool,
        method_info: impl Fn() -> clr::Result<u64> + Send + Sync + 'static,
    ) -> Result<MethodHandle> {
        self.resolved_delegate_binding(vm,types,identity,rva,target_type,is_static,move |_| Ok((entry,method_info()?)))
    }

    pub(crate) fn ordinary_delegate(&self, vm:&mut ImageRuntime, types:&RegisteredTypes, va:u64, delegate:u32, target_slot:u32)->Result<Option<MethodHandle>>{
        let (_,multicast)=types.metadata.by_value_type_index("mscorlib","System","MulticastDelegate")?;
        if types.metadata.parent_type(delegate)?!=multicast {return Ok(None)}
        let methods=types.metadata.owner_methods(delegate)?.map(|i|types.method_definition(i as u32)).collect::<Result<Vec<_>>>()?;
        let (_,obj)=types.metadata.by_value_type_index("mscorlib","System","Object")?;
        let (_,intptr)=types.metadata.by_value_type_index("mscorlib","System","IntPtr")?;
        let ctor=methods.iter().find(|m|m.name==".ctor" && m.parameters==[obj,intptr]).context("missing delegate constructor")?;
        let table=code::module_table(&types.pe,types.arch,ctor.image)?;
        let (rva,_)=code::method_body(&types.pe,table,ctor.image,ctor.token)?;
        if va!=types.pe.image_base()+u64::from(rva){return Ok(None)}
        let UsageIdentity::Method{method_def,class_arguments,method_arguments}=RuntimeMetadata::describe(types,target_slot)? else {bail!("invalid delegate method slot")};
        let target=types.method_definition(method_def)?;
        let invoke=methods.iter().find(|m|m.name=="Invoke").context("missing delegate Invoke")?;
        let same_type=|a,b|->Result<bool>{let (ap,af)=crate::types::type_row(&types.pe,types.table,a)?;let (bp,bf)=crate::types::type_row(&types.pe,types.table,b)?;Ok(ap==bp && af>>16==bf>>16)};
        ensure!(class_arguments.is_empty() && method_arguments.is_empty() && target.class_arity==0 && target.method_arity==0 && target.flags & 0x400==0 && same_type(target.return_type,invoke.return_type)? && invoke.parameters.len()==target.parameters.len(),"incompatible ordinary delegate signature");
        for (&formal,&actual) in invoke.parameters.iter().zip(&target.parameters){ensure!(same_type(formal,actual)?,"incompatible delegate parameter")}
        let table=code::module_table(&types.pe,types.arch,target.image)?;
        let (entry,_)=code::method_body(&types.pe,table,target.image,target.token)?;
        let target_type=FieldTarget::read(types,types.metadata.definition_byval(target.owner)?)?;
        let metadata=vm.metadata.clone();
        let method=self.delegate_binding(vm,types,UsageIdentity::Class{type_def:delegate},rva,entry,target_type,target.flags&16!=0,move ||metadata.resolved_slot(target_slot).ok_or_else(||clr::Error::Host("unresolved delegate MethodInfo".into())))?;
        Ok(Some(method))
    }

    pub(crate) fn virtual_delegate(&self, vm:&mut ImageRuntime, types:&RegisteredTypes, va:u64, delegate:u32, receiver:u32, slot:usize) -> Result<Option<MethodHandle>> {
        let (_, multicast) = types.metadata.by_value_type_index("mscorlib","System","MulticastDelegate")?;
        if types.metadata.parent_type(delegate)? != multicast {return Ok(None)}
        let (image,_,_,_)=types.metadata.layout_owner(delegate)?;
        let table=code::module_table(&types.pe,types.arch,image)?;
        let (_,object)=types.metadata.by_value_type_index("mscorlib","System","Object")?;
        let (_,intptr)=types.metadata.by_value_type_index("mscorlib","System","IntPtr")?;
        let methods=types.metadata.owner_methods(delegate)?.map(|i|types.method_definition(i as u32)).collect::<Result<Vec<_>>>()?;
        let Some(ctor)=methods.iter().find(|m|m.name==".ctor" && m.parameters==[object,intptr]) else {return Ok(None)};
        let (rva,_)=code::method_body(&types.pe,table,image,ctor.token)?;
        if types.pe.image_base()+u64::from(rva)!=va {return Ok(None)}
        let invoke=methods.iter().find(|m|m.name=="Invoke").context("missing delegate Invoke")?;
        let mut targets=HashMap::new();
        for owner in types.metadata.concrete_hierarchy(receiver)? {
            let index=types.metadata.virtual_method(owner,slot)?;
            let target=types.method_definition(index)?;
            ensure!(target.flags & 0x50 == 0x40 && target.method_arity==0 && target.class_arity==0 && target.parameters==invoke.parameters && target.return_type==invoke.return_type,"incompatible virtual delegate target");
            if target.flags & 0x400!=0 {continue}
            let module=code::module_table(&types.pe,types.arch,target.image)?;
            let (entry,_)=code::method_body(&types.pe,module,target.image,target.token)?;
            targets.insert(owner,(entry,UsageIdentity::Method{ method_def:index, class_arguments:Vec::new(),method_arguments:Vec::new()}));
        }
        let metadata=vm.metadata.clone();
        let registration=types.registration_id.clone();
        let field_type=FieldTarget::read(types,types.metadata.definition_byval(receiver)?)?;
        let method=self.resolved_delegate_binding(vm,types,UsageIdentity::Class{type_def:delegate},rva,field_type,false,move |actual|{
            let (rva,identity)=actual.and_then(|owner|targets.get(&owner)).ok_or_else(||clr::Error::Host("unknown virtual delegate receiver".into()))?;
            Ok((*rva,metadata.intern_context_method(&registration,identity).map_err(|e|clr::Error::Host(e.to_string()))?))
        })?;
        Ok(Some(method))
    }

    fn resolved_delegate_binding(&self, vm:&mut ImageRuntime, types:&RegisteredTypes, identity:UsageIdentity, rva:u32, target_type:FieldTarget, is_static:bool, resolve:impl Fn(Option<u32>)->clr::Result<(u32,u64)>+Send+Sync+'static) ->Result<MethodHandle> {
        let base = types.pe.image_base();
        let mut reader = burst_delegate::Reader {
            base: rva,
            bytes: burst_delegate::executable(&types.pe, rva, 23)?,
            pc: 0,
        };
        reader.take(&[0x49, 0x8b, 0x00, 0x48, 0x89, 0x41])?;
        let ptr = u32::from(reader.byte()?);
        reader.take(&[0x4c, 0x89, 0x41])?;
        let info = u32::from(reader.byte()?);
        reader.take(&[0x48, 0x83, 0xc1])?;
        let receiver = u32::from(reader.byte()?);
        reader.take(&[0x48, 0x89, 0x11])?;
        ensure!(
            crate::array_empty::is_write_barrier(
                types,
                base + u64::from(reader.rel(&[0xe9], &[])?)
            ),
            "invalid delegate publication barrier"
        );
        let delegate = types
            .metadata
            .named_type("mscorlib", "System", "Delegate")?;
        let layout = types.class_layout(delegate)?;
        for (name, offset, ty) in [
            ("method_ptr", ptr, 0x18),
            ("method", info, 0x18),
            ("m_target", receiver, 0x1c),
        ] {
            ensure!(
                layout.fields.iter().any(|f| f.name == name
                    && f.storage == (FieldStorage::Instance { offset })
                    && f.width == Some(8)
                    && f.type_tag == ty),
                "delegate field mismatch: {name}"
            );
        }
        let store = self.store.clone();
        Ok(vm.shared_runtime().lock()?.define_scalar_callback(
            2,
            false,
            Arc::new(move |rt, args| {
                let mut st = lock(&store)?;
                let receiver_id = args[1].as_i32()?;
                if st.heap_id != Some(rt.heap.id()) || (receiver_id == 0) != is_static {
                    return Err(clr::Error::Host("incompatible delegate receiver".into()));
                }
                let bound = target_type.checked(&st, receiver_id)?;
                let (entry,handle) = resolve(st.instances.get(&receiver_id).map(|o|o.shape.owner))?;
                let inst = st
                    .instances
                    .get_mut(&args[0].as_i32()?)
                    .filter(|o| o.shape.assignable.contains(&identity))
                    .ok_or_else(|| clr::Error::Host("invalid delegate instance".into()))?;
                let field = inst
                    .shape
                    .fields
                    .iter()
                    .find(|f| f.offset == receiver && f.owner == delegate)
                    .and_then(|f| f.reference)
                    .ok_or_else(|| clr::Error::Host("missing delegate target slot".into()))?;
                let ObjectData::Array { elements, .. } = rt.heap.get_mut(inst.root.object())?
                else {
                    return Err(clr::Error::Host("invalid delegate storage".into()));
                };
                elements.set(field, bound.map_or(Value::Null, Value::Object))?;
                for (offset, value) in [(ptr, base + u64::from(entry)), (info, handle)] {
                    let start = (offset - HEADER) as usize;
                    inst.bytes[start..start + 8].copy_from_slice(&value.to_le_bytes());
                }
                Ok(None)
            }),
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT; installed Func<MethodInfo> closure and PE"]
    fn installed_closed_delegate_preserves_target_and_method_identity() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var("ROOM_GIRL_ROOT")?);
        let bytes =
            std::fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        let image = std::fs::read(root.join("GameAssembly.dll"))?;
        let meta = crate::Metadata::parse(&bytes)?;
        let types = RegisteredTypes::parse(&meta, &image)?;
        let metadata = RuntimeMetadata::default();
        let factory_class = RuntimeMetadata::describe(&types, 0x34e17d8)?;
        let UsageIdentity::Class { type_def: closure } =
            RuntimeMetadata::describe(&types, 0x349de98)?
        else {
            bail!("expected closure")
        };
        let target_slot = 0x349aca8;
        let target = metadata.resolve(&types, target_slot)?;
        let UsageIdentity::Method { method_def, .. } = target.identity else {
            bail!("expected MethodDef")
        };
        let method = types.method_definition(method_def)?;
        assert_eq!(method.owner, closure);
        let module = code::module_table(&types.pe, types.arch, method.image)?;
        let base = types.pe.image_base();
        let entry =
            base + u64::from(code::method_body(&types.pe, module, method.image, method.token)?.0);
        let mut objects = ManagedObjects::default();
        let mut vm = ImageRuntime::new(Default::default());
        let factory = objects.allocator_for(&mut vm, &types, factory_class, None)?;
        let func = vm.invoke(factory, &[])?.unwrap();
        let guard = vm.shared_runtime().lock()?.define_scalar_callback(
            0,
            false,
            Arc::new(|_, _| Ok(None)),
        )?;
        let closure_factory = objects.allocator(&mut vm, &types, closure, guard)?;
        let receiver = vm.invoke(closure_factory, &[])?.unwrap();
        let ctor = objects
            .link_delegate(
                &mut vm,
                &types,
                &metadata,
                base + 0x4c7790,
                0x34e17d8,
                0x34bfb08,
                target_slot,
            )?
            .context("delegate constructor")?;
        assert!(
            vm.invoke(ctor.clone(), &[func.clone(), Value::I32(0)])
                .is_err()
        );
        vm.invoke(ctor, &[func.clone(), receiver.clone()])?;
        let shared = vm.shared_runtime();
        let mut rt = shared.lock()?;
        rt.collect_garbage()?;
        let snap = objects.inspect(&rt, func.as_i32()?)?;
        let fields = |offset| {
            &snap
                .fields
                .iter()
                .find(|f| f.offset == offset)
                .unwrap()
                .value
        };
        assert_eq!(
            fields(16),
            &FieldValue::Scalar(entry.to_le_bytes().to_vec())
        );
        assert_eq!(
            fields(40),
            &FieldValue::Scalar(target.handle.to_le_bytes().to_vec())
        );
        let receiver_object = lock(&objects.store)?.instances[&receiver.as_i32()?]
            .root
            .object();
        assert_eq!(fields(32), &FieldValue::Reference(Some(receiver_object)));
        assert_eq!(fields(104), &FieldValue::Reference(None));
        Ok(())
    }
}
