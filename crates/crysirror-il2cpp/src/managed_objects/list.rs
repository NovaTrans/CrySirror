// SPDX-License-Identifier: MPL-2.0
//! The reference-shared corlib List<T> allocates its own empty T[] in the
//! closed class initializer. Each default instance starts with that same array.
use super::*;
use crate::{RuntimeMetadata, array_empty::{ContextTable,open_argument,shared_reference_method}, burst_delegate::{check_generic_target,executable,generic_table,helper_target},class_statics::Initializer,code};

fn field(types:&RegisteredTypes, owner:u32,arg:u32,statics:bool) -> Result<ReferenceField>{
    let parameter=(0x13,types.metadata.sole_generic_parameter(owner,false)?);
    let name=if statics {"_emptyArray"} else {"_items"};
    let mut key=None;
    for i in types.metadata.layout_owner(owner)?.3 {
        let (n,ty,token)=types.metadata.layout_field(i)?;
        if n!=name {continue}
        open_argument(types,ty,None,parameter)?;
        let ( _,bits)=crate::types::type_row(&types.pe,types.table,ty)?;
        ensure!((bits&0x10!=0)==statics && key.replace(token).is_none(),"invalid list field");
    }
    let class=UsageIdentity::GenericClass{type_def:owner,arguments:vec![arg]};
    Ok(ReferenceField{receiver:(!statics).then_some(class),class_argument:Some(arg),key:(owner,key.context("missing list array field")?),target:FieldTarget{nominal:UsageIdentity::VectorClass{element:arg},array_element:Some((arg,ref_identity(types,arg)?,true))}})
}

impl ManagedObjects{
    pub(crate) fn list_initializer(&mut self,vm:&mut ImageRuntime,types:&RegisteredTypes,owner:u32,args:&[u32])->Result<Option<MethodHandle>>{
        if types.metadata.version()!=27 || types.arch!=code::Architecture::Amd64 || owner!=types.metadata.named_type("mscorlib","System.Collections.Generic","List`1")? {return Ok(None)}
        let [arg]=*args else {bail!("invalid List arity")};
        let class=UsageIdentity::GenericClass{type_def:owner,arguments:vec![arg]};
        if let Some(m)=self.list_initializers.get(&class){return Ok(Some(m.clone()))}
        let module=code::module_table(&types.pe,types.arch,"mscorlib.dll")?;
        let generic=generic_table(&types.metadata,types,module)?;
        let ctor=types.metadata.class_initializer_index(owner)?.context("missing list initializer")?;
        let entry=shared_reference_method(types,generic,ctor,arg)?;
        let context=ContextTable::for_image(types,module,"mscorlib.dll")?.entries::<43>(types.metadata.runtime_class_token(owner)?)?;
        let p=(0x13,types.metadata.sole_generic_parameter(owner,false)?);
        ensure!(context[0].0==2 && context[1].0==2);
        open_argument(types,context[0].1,Some(owner),p)?;
        open_argument(types,context[1].1,None,p)?;
        let pe=&types.pe;
        ensure!(executable(pe,entry+0x27,11)?==[0x48,0x8b,0x83,0xc0,0,0,0,0x48,0x8b,0x58,8]
            && executable(pe,entry+0x43,5)?==[0x33,0xd2,0x48,0x8b,0xcb]
            && helper_target(pe,helper_target(pe,entry+0x48,&[0xe8])?,&[0x8b,0xd2,0xe9])?==helper_target(pe,pe.export_rva("il2cpp_array_new_specific")?,&[0xe9])?
            && executable(pe,entry+0x80,13)?==[0x48,0x8b,0x8b,0xb8,0,0,0,0x48,0x8b,0xd7,0x48,0x89,0x39]
            && crate::array_empty::is_write_barrier(types,pe.image_base()+u64::from(helper_target(pe,entry+0x9c,&[0xe9])?)),"unknown List<T> initialization");
        let storage=field(types,owner,arg,true)?;
        let new=self.link_vector(vm,types,arg,VectorOp::New)?;
        let store=self.store.clone();
        let init=vm.shared_runtime().lock()?.define_scalar_runtime_action(move |rt|{
            let array=rt.invoke_preserving_exception(new.clone(),&[Value::I32(0)])?.ok_or_else(||clr::Error::Host("missing list backing vector".into()))?;
            storage.access(rt,&store,&[array],true)?;
            Ok(())
        })?;
        let guard=Initializer::new(vm)?;
        guard.begin_link()?.context("duplicate list initializer")?.finish_link(Ok(init))?;
        self.list_initializers.insert(class,guard.method.clone());
        Ok(Some(guard.method))
    }
    pub(crate) fn list_constructor(&mut self,vm:&mut ImageRuntime,types:&RegisteredTypes,va:u64,class:u32,slot:u32)->Result<Option<MethodHandle>>{
        let UsageIdentity::GenericClass{type_def:owner,arguments}=RuntimeMetadata::describe(types,class)? else{return Ok(None)};
        if owner!=types.metadata.named_type("mscorlib","System.Collections.Generic","List`1")? {return Ok(None)}
        let UsageIdentity::Method{method_def,class_arguments,method_arguments}=RuntimeMetadata::describe(types,slot)? else{return Ok(None)};
        let m=types.method_definition(method_def)?;
        if m.owner!=owner || m.name!=".ctor" || !m.parameters.is_empty(){return Ok(None)}
        let [arg]=arguments[..]else{bail!("invalid list arity")};
        ensure!(class_arguments==arguments && method_arguments.is_empty());
        let module=code::module_table(&types.pe,types.arch,m.image)?;
        let generic=generic_table(&types.metadata,types,module)?;
        let pe=&types.pe;
        let rva=u32::try_from(va.checked_sub(pe.image_base()).context("invalid list entry")?)?;
        check_generic_target(types,generic,slot,rva)?;
        ensure!(executable(pe,rva+0xbb,17)?==[0x48,0x8b,0x83,0xb8,0,0,0,0x48,0x8d,0x4e,0x10,0x48,0x8b,0x10,0x48,0x89,0x11]
            && crate::array_empty::is_write_barrier(types,pe.image_base()+u64::from(helper_target(pe,rva+0xdb,&[0xe9])?)),"unknown default List constructor");
        let static_field=field(types,owner,arg,true)?;
        let items=field(types,owner,arg,false)?;
        let store=self.store.clone();
        let init=self.list_initializer(vm,types,owner,&arguments)?.context("missing list initializer")?;
        Ok(Some(vm.shared_runtime().lock()?.define_scalar_callback(1,false,Arc::new(move |rt,args|{
            rt.invoke_preserving_exception(init.clone(),&[])?;
            let array=static_field.access(rt,&store,&[],false)?.ok_or_else(||clr::Error::Host("missing initialized list array".into()))?;
            items.access(rt,&store,&[args[0].clone(),array],true)
        }))?))
    }
}
