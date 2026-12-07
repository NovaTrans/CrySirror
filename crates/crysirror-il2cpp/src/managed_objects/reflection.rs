// SPDX-License-Identifier: MPL-2.0
//! Il2CppReflectionType objects are interned per domain. Their _impl field
//! carries the domain's metadata handle, never an address in the host process.
use super::*;
use crate::{RuntimeMetadata, burst_delegate::{executable, helper_target}};

pub(crate) fn is_get_type(types: &RegisteredTypes, va: u64) -> bool {
    fn check(types: &RegisteredTypes, va: u64) -> Result<()> {
        let pe = &types.pe;
        ensure!(types.metadata.version() == 27 && types.arch == crate::code::Architecture::Amd64);
        let entry = u32::try_from(va.checked_sub(pe.image_base()).context("foreign entry")?)?;
        let glue = helper_target(pe, entry, &[0xe9])?;
        let reflect = helper_target(pe, glue, &[0x48,0x8b,0x09,0x48,0x83,0xc1,0x20,0xe9])?;
        ensure!(reflect == helper_target(pe, pe.export_rva("il2cpp_type_get_object")?, &[0xe9])?);
        let allocator = helper_target(pe,reflect+0xc5,&[0xe8])?;
        ensure!(crate::object_new::is_object_new(types, pe.image_base()+u64::from(allocator)));
        ensure!(executable(pe,reflect+0xca,7)? == [0x48,0x8b,0xf8,0x48,0x89,0x70,0x10]);
        Ok(())
    }
    check(types,va).is_ok()
}

impl ManagedObjects {
    pub(crate) fn object_get_type(&mut self, vm:&mut ImageRuntime, types:&RegisteredTypes, initializer:MethodHandle, from_handle:Option<u32>) -> Result<MethodHandle> {
        let runtime_type = types.metadata.named_type("mscorlib","System","RuntimeType")?;
        let base = types.metadata.named_type("mscorlib","System","Type")?;
        let handle_class = types.metadata.named_type("mscorlib","System","RuntimeTypeHandle")?;
        let shape = Arc::new(Shape::read(types,runtime_type)?);
        let layout = types.class_layout(base)?;
        ensure!(layout.fields.iter().any(|f| f.name=="_impl" && f.width==Some(8) && f.storage==(FieldStorage::Instance{offset:16}) && types.class_definition(f.type_index).ok()==Some(handle_class)), "invalid reflection type handle field");
        let definitions=(0..if from_handle.is_none(){types.metadata.type_count()}else{0}).map(|i| {
            let def=i as u32;
            Ok((types.metadata.type_generic_arity(def)?==0).then_some(types.metadata.definition_byval(def)?))
        }).collect::<Result<Vec<_>>>()?;
        let cache=vm.metadata.clone();
        let registration=types.registration_id.clone();
        let store=self.store.clone();
        let shared=vm.shared_runtime();
        let mut rt=shared.lock()?;
        self.bind_domain(rt.heap.id(),types)?;
        Ok(rt.define_scalar_callback(usize::from(from_handle.is_none()),true,Arc::new(move |rt,args| {
            let index=if let Some(index)=from_handle {index} else {
            let receiver=args[0].as_i32()?;
            if receiver==0 {return Err(clr::Error::Managed{type_name:"System.NullReferenceException".into(),message:"null GetType receiver".into(),stack_trace:Vec::new()})}
            {
                let st=lock(&store)?;
                let obj=st.instances.get(&receiver).filter(|_|st.heap_id==Some(rt.heap.id())).ok_or_else(||clr::Error::Unsupported("GetType on a non-instance IL2CPP representation".into()))?;
                definitions.get(obj.shape.owner as usize).copied().flatten().ok_or_else(||clr::Error::Unsupported("GetType requires a closed type descriptor".into()))?
            }};
            let id=type_object(rt,&store,&shape,&initializer,&cache,&registration,index)?;
            Ok(Some(Value::I32(id)))
        }))?)
    }
}

fn type_object(rt:&mut Runtime, store:&Mutex<Store>, shape:&Arc<Shape>, guard:&MethodHandle, metadata:&RuntimeMetadata, registration:&Arc<()>, index:u32) -> clr::Result<i32> {
    if let Some(&id)=lock(store)?.reflection_types.get(&index){return Ok(id)}
    let id=allocate(rt,store,shape,Some(guard))?;
    let mut st=lock(store)?;
    // The class initializer may already have requested the very same type.
    if let Some(&existing)=st.reflection_types.get(&index){return Ok(existing)}
    st.reflection_types.try_reserve(1).map_err(limit)?;
    let handle=metadata.intern_type(registration,index).map_err(|e|clr::Error::Host(e.to_string()))?;
    let obj=st.instances.get_mut(&id).ok_or_else(||clr::Error::Host("unpublished reflection object".into()))?;
    obj.bytes[..8].copy_from_slice(&handle.to_le_bytes());
    st.reflection_types.insert(index,id);
    Ok(id)
}
