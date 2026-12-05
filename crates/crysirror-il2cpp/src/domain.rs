// SPDX-License-Identifier: MPL-2.0
//! Per-installation IL2CPP code domain. Resolve image-local method tokens,
//! translate on first use, then invoke the cached CIL in the resident Rust CLR.
use crate::{
    clr::{MethodHandle, RuntimeConfig, Value},
    metadata::Metadata,
    native_image::{self, ImageRuntime},
};
use crate::{
    code as il2cpp_code,
    types::{Primitive, RegisteredTypes, StaticSignature},
};
use anyhow::{Context, Result, ensure};
use std::collections::HashMap;

mod closed_statics;
mod environment;
mod exceptions;
mod regex_timeout;

/// Windows PE section initialization at the preferred image base. The CLR owns
/// later mutations. Executable bytes and host pointers never become data fields.
pub(crate) fn module_byte(
    pe: &crysirror_resource::pe::PeData<'_>,
    rva: u32,
    write: bool,
) -> Result<u8> {
    let mut matches = pe.sections().iter().filter(|section| {
        rva.checked_sub(section.rva)
            .is_some_and(|off| off < section.virtual_size)
    });
    let section = matches
        .next()
        .with_context(|| format!("unmapped guest data RVA {rva:#x}"))?;
    ensure!(
        matches.next().is_none(),
        "overlapping guest data sections at RVA {rva:#x}"
    );
    ensure!(
        section.characteristics & 0x6000_0000 == 0x4000_0000,
        "guest data RVA {rva:#x} outside readable non-code section"
    );
    ensure!(
        !write || section.characteristics & 0x8000_0000 != 0,
        "write to read-only guest data RVA {rva:#x}"
    );
    if rva - section.rva >= section.file_size {
        Ok(0)
    } else {
        Ok(pe.rva_slice(rva, 1)?[0])
    }
}

pub(crate) fn immutable_qword(pe: &crysirror_resource::pe::PeData<'_>, rva: u32) -> Result<u64> {
    Ok(u64::from_le_bytes(immutable_scalar(pe, rva)?))
}
fn immutable_scalar<const N: usize>(
    pe: &crysirror_resource::pe::PeData<'_>,
    rva: u32,
) -> Result<[u8; N]> {
    let end = rva
        .checked_add(u32::try_from(N)?)
        .context("scalar constant address overflow")?;
    let mut overlaps = pe
        .sections()
        .iter()
        .filter(|s| rva < s.rva.saturating_add(s.virtual_size) && s.rva < end);
    let section = overlaps.next().context("unmapped scalar constant")?;
    ensure!(
        overlaps.next().is_none()
            && section.characteristics & 0xe000_0000 == 0x4000_0000
            && crate::code::within_section(section, rva, N),
        "scalar constant outside a unique backed read-only section"
    );
    Ok(pe.rva_slice(rva, N)?.try_into()?)
}

struct Compiled {
    method: MethodHandle,
    signature: StaticSignature,
}

pub struct Domain<'m, 'p> {
    modules: HashMap<String, il2cpp_code::Pointers<'p>>,
    metadata: Metadata<'m>,
    types: RegisteredTypes<'m, 'p>,
    methods: HashMap<(String, u32), Compiled>,
    call_targets: Option<il2cpp_code::CallIndex<'m>>,
    instance_methods: HashMap<(String, u32), MethodHandle>,
    objects: crate::managed_objects::ManagedObjects,
    closed_statics: HashMap<(u32, u32), closed_statics::Cells>,
    statics: crate::class_statics::Statics,
    pending_constructors: HashMap<(String, u32), crate::class_statics::Initializer>,
    unity_api: crate::xr_system::UnityApi,
    unity_objects: crate::unity_objects::UnityObjects,
    burst: crate::burst_delegate::Bindings,
    direct: crate::burst_direct::DirectCalls,
    vm: ImageRuntime,
}

struct MethodResolver<'a, 'm, 'p> {
    domain: &'a mut Domain<'m, 'p>,
    callers: &'a mut Vec<(String, u32)>,
}

impl native_image::Resolver for MethodResolver<'_, '_, '_> {
    fn call(&mut self, va: u64, argument: Option<u64>) -> Result<native_image::CallTarget> {
        self.domain.link_native_call(va, argument, self.callers)
    }

    fn regex_instance(&mut self, va: u64, owner: u32) -> Result<Option<(MethodHandle, bool)>> {
        let d = &mut self.domain;
        if d.types.arch != il2cpp_code::Architecture::Amd64 || d.metadata.version() != 27 {
            return Ok(None);
        }
        let Ok((regex, _)) =
            d.metadata
                .by_value_type_index("System.dll", "System.Text.RegularExpressions", "Regex")
        else {
            return Ok(None);
        };
        if owner != regex {
            return Ok(None);
        }
        let Ok((image, token)) = d.callee_token(va) else {
            return Ok(None);
        };
        if image != "System.dll" {
            return Ok(None);
        }
        let (_, string) = d
            .metadata
            .by_value_type_index("mscorlib", "System", "String")?;
        let (options, _) = d.metadata.by_value_type_index(
            "System",
            "System.Text.RegularExpressions",
            "RegexOptions",
        )?;
        let mut op = None;
        for index in d.metadata.owner_methods(owner)? {
            let m = d.types.method_definition(index as u32)?;
            if m.token != token {
                continue;
            }
            if m.flags & (0x10 | 0x40 | 0x400 | 0x2000) != 0
                || m.method_arity != 0
                || m.class_arity != 0
            {
                return Ok(None);
            }
            let matches = match (m.name, m.parameters.as_slice()) {
                (".ctor", [p, o])
                    if *p == string
                        && d.types.class_definition(*o)? == options
                        && d.types.primitive(m.return_type)? == Primitive::Void =>
                {
                    false
                }
                ("IsMatch", [p])
                    if *p == string && d.types.primitive(m.return_type)? == Primitive::Bool =>
                {
                    true
                }
                _ => return Ok(None),
            };
            op = Some(matches);
            break;
        }
        let Some(is_match) = op else { return Ok(None) };
        let layout = d.types.class_layout(owner)?;
        let def = layout
            .fields
            .iter()
            .find(|f| f.name == "DefaultMatchTimeout")
            .context("Regex.DefaultMatchTimeout")?;
        let (span, _) = d
            .metadata
            .by_value_type_index("mscorlib", "System", "TimeSpan")?;
        ensure!(
            d.types.class_definition(def.type_index)? == span
                && matches!(
                    def.storage,
                    crate::class_layout::FieldStorage::Static { .. }
                ),
            "unexpected Regex timeout field"
        );
        let timeout = d.statics.wide_field(&mut d.vm, def)?;
        Ok(Some((
            d.objects
                .link_regex(&mut d.vm, &layout, timeout, is_match)?,
            is_match,
        )))
    }
    fn managed_qword_call(&mut self, va: u64) -> Result<Option<native_image::ManagedQwordCall>> {
        self.domain.link_regex_timeout(va, self.callers)
    }
    fn constant_interval(&mut self, va: u64, arg: u64) -> Result<Option<(Vec<MethodHandle>, i64)>> {
        let d = &mut self.domain;
        let Some(plan) = crate::time_interval::recognize(&d.types, va, arg)? else {
            return Ok(None);
        };
        let mut actions = Vec::new();
        for g in plan.guards {
            let metadata = d.vm.link_metadata(&d.types, g.slot)?.method;
            let guard = d.link_initializer(g.owner, self.callers)?;
            let check = d.statics.load(
                &mut d.vm,
                g.slot,
                crate::UsageIdentity::Class { type_def: g.owner },
            )?;
            actions.push(d.vm.guarded_class(g.flag, metadata, check, guard.method, &d.types.pe)?);
        }
        Ok(Some((actions, plan.ticks)))
    }
    fn i64_to_f64_bits(&mut self, va: u64) -> Result<bool> {
        let d = &mut self.domain;
        let rva = u32::try_from(
            va.checked_sub(d.types.pe.image_base())
                .context("guest code address")?,
        )?;
        let body = crate::burst_delegate::executable(&d.types.pe, rva, 12)?;
        // Spill RCX into its caller-provided home and reload the identical bits
        // in XMM0. The complete registered method returns immediately.
        Ok(body
            == [
                0x48, 0x89, 0x4c, 0x24, 8, 0xf2, 0x0f, 0x10, 0x44, 0x24, 8, 0xc3,
            ]
            && d.call_index()?.contains(va))
    }
    fn immutable_dword(&self, rva: u32) -> Result<u32> {
        Ok(u32::from_le_bytes(immutable_scalar(
            &self.domain.types.pe,
            rva,
        )?))
    }
    fn immutable_qword(&self, rva: u32) -> Result<u64> {
        immutable_qword(&self.domain.types.pe, rva)
    }

    fn allocator(
        &mut self,
        va: u64,
        slot: u32,
    ) -> Result<
        Option<(
            crate::clr::MethodHandle,
            crate::native_image::AllocationType,
        )>,
    > {
        use crate::native_image::AllocationType;
        let d = &mut self.domain;
        if !crate::object_new::is_object_new(&d.types, va) {
            return Ok(None);
        }
        let identity = crate::RuntimeMetadata::describe(&d.types, slot)?;
        Ok(Some(match identity {
            crate::UsageIdentity::Class { type_def } => {
                let init = d.link_initializer(type_def, self.callers)?;
                (
                    d.objects
                        .allocator(&mut d.vm, &d.types, type_def, init.method)?,
                    AllocationType::Definition(type_def),
                )
            }
            crate::UsageIdentity::GenericClass {
                type_def,
                ref arguments,
            } => {
                let guard = if let Some(list)=d.objects.list_initializer(&mut d.vm,&d.types,type_def,arguments)?{Some(list)} else {d.objects.lazy_initializer(
                    &mut d.vm,
                    &d.types,
                    d.burst.metadata(),
                    type_def,
                    arguments,
                )?};
                (
                    d.objects
                        .allocator_for(&mut d.vm, &d.types, identity, guard)?,
                    AllocationType::Constructed(slot),
                )
            }
            _ => anyhow::bail!("invalid IL2CPP allocation class"),
        }))
    }
    fn closed_static_clear(&mut self, va: u64, slot: u32) -> Result<Option<MethodHandle>> {
        self.domain.closed_clear(slot, va)
    }
    fn instance_method(
        &mut self,
        va: u64,
        owner: u32,
        parameters: &[native_image::InstanceArgument],
        virtual_entry: bool,
    ) -> Result<Option<(MethodHandle, Option<u32>)>> {
        let d = &mut self.domain;
        if d.metadata.version() != 27 || d.types.arch != il2cpp_code::Architecture::Amd64 {
            return Ok(None);
        }
        let Ok((image, token)) = d.callee_token(va) else {
            return Ok(None);
        };
        if !virtual_entry && parameters.is_empty() && image=="mscorlib.dll" && crate::managed_objects::reflection::is_get_type(&d.types,va) {
            let object = d.metadata.named_type("mscorlib","System","Object")?;
            let (base,ret) = d.metadata.by_value_type_index("mscorlib","System","Type")?;
            ensure!(d.metadata.owner_methods(object)?.any(|i|d.types.method_definition(i as u32).is_ok_and(|m|m.token==token && m.name=="GetType" && m.parameters.is_empty() && m.return_type==ret && m.flags & 0x10==0)), "unregistered Object.GetType entry");
            let runtime_type = d.metadata.named_type("mscorlib","System","RuntimeType")?;
            let guard=d.link_initializer(runtime_type,self.callers)?;
            let action=d.objects.object_get_type(&mut d.vm,&d.types,guard.method,None)?;
            return Ok(Some((action,Some(base))))
        }
        let (declaring_image, _, _, _) = d.metadata.layout_owner(owner)?;
        if declaring_image != image {
            return Ok(None);
        }
        let mut declared = None;
        for i in d.metadata.owner_methods(owner)? {
            let m = d.types.method_definition(i as u32)?;
            if m.token != token {
                continue;
            }
            if m.flags & (0x10|0x400) != 0 || (m.flags & 0x40 != 0) != virtual_entry
                || m.class_arity != 0
                || m.method_arity != 0
                || m.parameters.len() != parameters.len()

            {
                return Ok(None);
            }
            let mut descriptors = Vec::with_capacity(parameters.len());
            for (&actual, &expected) in parameters.iter().zip(&m.parameters) {
                let valid = match actual {
                    native_image::InstanceArgument::Descriptor(_) => false,
                    native_image::InstanceArgument::Scalar => d
                        .types
                        .primitive(expected)
                        .is_ok_and(|p| p == Primitive::I32),
                    native_image::InstanceArgument::Class(def) => {
                        crate::managed_objects::nominal_types(&d.types, d.metadata.definition_byval(def)?)?
                            .contains(&crate::managed_objects::ref_identity(&d.types, expected)?)
                    }
                    native_image::InstanceArgument::Vector(element)=>d.types.class_identity(expected).ok()==Some(crate::UsageIdentity::VectorClass{element}),
                    native_image::InstanceArgument::Factory(slot) => {
                        let crate::UsageIdentity::Method {
                            method_def,
                            class_arguments,
                            ..
                        } = crate::RuntimeMetadata::describe(&d.types, slot)?
                        else {
                            return Ok(None);
                        };
                        let factory = d.types.method_definition(method_def)?;
                        d.types.class_identity(expected)?
                            == crate::UsageIdentity::GenericClass {
                                type_def: factory.owner,
                                arguments: class_arguments,
                            }
                    }
                };
                if !valid {
                    return Ok(None);
                }
                descriptors.push(match actual {
                    native_image::InstanceArgument::Class(_) => native_image::InstanceArgument::Class(d.types.class_definition(expected)?),
                    other => other,
                });
            }
            let result = match d.types.primitive(m.return_type) {
                Ok(Primitive::Void) => None,
                _ => match crate::managed_objects::ref_identity(&d.types, m.return_type)? {
                    crate::UsageIdentity::Class {type_def} => Some(type_def),
                    _ => return Ok(None),
                },
            };
            declared = Some((descriptors, result));
            break;
        }
        let Some((parameters, result)) = declared else { return Ok(None) };
        let key = (image.trim_end_matches(".dll").to_owned(), token);
        if let Some(method) = d.instance_methods.get(&key) {
            return Ok(Some((method.clone(), result)));
        }
        ensure!(
            d.instance_methods.len() < 8192 && self.callers.len() < 32 && !self.callers.contains(&key),
            "recursive or excessive instance method linkage"
        );
        let table = il2cpp_code::module_table(&d.types.pe, d.types.arch, image)?;
        let (rva, bytes) = il2cpp_code::method_body(&d.types.pe, table, image, token)?;
        ensure!(
            d.types.pe.image_base() + u64::from(rva) == va,
            "instance method entry mismatch"
        );
        let mut owners=vec![native_image::InstanceArgument::Class(owner)];
        owners.extend_from_slice(&parameters);
        let sig = StaticSignature {
            parameters: vec![Primitive::I32; owners.len()],
            result: if result.is_some() {Primitive::I32} else {Primitive::Void},
        };
        self.callers.push(key.clone());
        let body = native_image::lift_typed(
            d.types.arch,
            bytes,
            d.types.pe.image_base(),
            rva,
            &sig,
            &mut MethodResolver {
                domain: d,
                callers: self.callers,
            },
            &owners,
            result,
        );
        self.callers.pop();
        let body = body.with_context(|| {
            format!("{image} instance method {token:#010x} at RVA {rva:#x}")
        })?;
        let method = d.vm.install(&sig, body, |rva, write| {
            module_byte(&d.types.pe, rva, write)
        })?;
        d.instance_methods.insert(key, method.clone());
        Ok(Some((method,result)))
    }
    fn assignable_to(&mut self,owner:u32,slot:u32)->Result<bool>{
        let d=&self.domain;
        let target=crate::RuntimeMetadata::describe(&d.types,slot)?;
        Ok(crate::managed_objects::nominal_types(&d.types,d.metadata.definition_byval(owner)?)?.contains(&target))
    }
    fn reference_comparison(&mut self,va:u64)->Result<Option<MethodHandle>>{
        let d=&mut self.domain;
        let pe=&d.types.pe;
        let Some(rva)=va.checked_sub(pe.image_base()).and_then(|v|u32::try_from(v).ok()) else{return Ok(None)};
        let Ok(body)=crate::burst_delegate::executable(pe,rva,7) else{return Ok(None)};
        let unequal=match body {
            [0x48,0x3b,0xca,0x0f,0x94,0xc0,0xc3]=>false,
            [0x48,0x3b,0xca,0x0f,0x95,0xc0,0xc3]=>true,
            _=>return Ok(None),
        };
        if !d.call_index()?.contains(va){return Ok(None)}
        Ok(Some(d.vm.shared_runtime().lock()?.define_scalar_callback(2,true,std::sync::Arc::new(move |_,args|Ok(Some(Value::I32(i32::from((args[0].as_i32()?==args[1].as_i32()?) != unequal))))))?))
    }
    fn nonnull_helper(&mut self,va:u64)->Result<Option<MethodHandle>>{
        let pe=&self.domain.types.pe;
        let Some(rva)=va.checked_sub(pe.image_base()).and_then(|v|u32::try_from(v).ok()) else{return Ok(None)};
        if crate::burst_delegate::executable(pe,rva,14).ok()!=Some(&[0x48,0x83,0xec,0x28,0x48,0x85,0xc9,0x74,5,0x48,0x83,0xc4,0x28,0xc3]){return Ok(None)}
        self.null_throw_block(rva+14)
    }
    fn unbound_branch_call(&mut self,site:u32,va:u64)->Result<Option<MethodHandle>>{
        let d=&self.domain;
        let rva=u32::try_from(va.checked_sub(d.types.pe.image_base()).context("foreign call target")?)?;
        crate::burst_delegate::executable(&d.types.pe,rva,1)?;
        let (image,token)=self.callers.last().cloned().context("missing native call owner")?;
        Ok(Some(d.vm.shared_runtime().lock()?.define_scalar_action(move ||Err(crate::clr::Error::Unsupported(format!("{image} MethodDef {token:#010x} at RVA {site:#x}: no registered native callee at guest VA {va:#x}"))))?))
    }
    fn descriptor_equality(&mut self, va:u64)->Result<bool>{
        let pe=&self.domain.types.pe;
        let Some(rva)=va.checked_sub(pe.image_base()).and_then(|v|u32::try_from(v).ok()) else{return Ok(false)};
        Ok(crate::burst_delegate::executable(pe,rva,7).ok()==Some(&[0x48,0x3b,0xca,0x0f,0x94,0xc0,0xc3]))
    }
    fn descriptor_result(&mut self,va:u64,slot:u32,tail:bool)->Result<Option<(MethodHandle,u32)>>{
        use crate::burst_delegate::{helper_target,executable};
        let d=&mut self.domain;
        let pe=&d.types.pe;
        let rva=u32::try_from(va.checked_sub(pe.image_base()).context("foreign type conversion")?)?;
        let crate::UsageIdentity::Type{type_index}=crate::RuntimeMetadata::describe(&d.types,slot)? else {return Ok(None)};
        let runtime_type=d.metadata.named_type("mscorlib","System","RuntimeType")?;
        if tail {
            let shim=helper_target(pe,rva,&[0xe9])?;
            ensure!(executable(pe,shim,7)?==[0x48,0x83,0xec,0x28,0xb2,1,0xe8] && helper_target(pe,shim+11,&[0x48,0x8d,0x48,0x20,0x48,0x83,0xc4,0x28,0xe9])?==helper_target(pe,pe.export_rva("il2cpp_type_get_object")?,&[0xe9])?,"unrecognized type conversion");
            let def=d.types.class_identity(type_index)?;
            let crate::UsageIdentity::Class{type_def}=def else {anyhow::bail!("unsupported constructed type conversion")};
            let canonical=d.metadata.definition_byval(type_def)?;
            let guard=d.link_initializer(runtime_type,self.callers)?;
            let method=d.objects.object_get_type(&mut d.vm,&d.types,guard.method,Some(canonical))?;
            return Ok(Some((method,runtime_type)))
        }
        let Ok((image,token))=d.callee_token(va) else {return Ok(None)};
        let ty=d.metadata.named_type("mscorlib","System","Type")?;
        let (_,arg)=d.metadata.by_value_type_index("mscorlib","System","RuntimeTypeHandle")?;
        if image!="mscorlib.dll" || !d.metadata.owner_methods(ty)?.any(|i|d.types.method_definition(i as u32).is_ok_and(|m|m.token==token && m.name=="GetTypeFromHandle" && m.parameters==[arg] && m.flags & 0x10!=0)){return Ok(None)}
        let table=il2cpp_code::module_table(&d.types.pe,d.types.arch,image)?;
        let (_,bytes)=il2cpp_code::method_body(&d.types.pe,table,image,token)?;
        let sig=StaticSignature{parameters:vec![Primitive::I32],result:Primitive::I32};
        let lifted=native_image::lift_typed(d.types.arch,bytes,d.types.pe.image_base(),rva,&sig,&mut MethodResolver{domain:d,callers:self.callers},&[native_image::InstanceArgument::Descriptor(slot)],Some(runtime_type))?;
        let method=d.vm.install(&sig,lifted,|r,w|module_byte(&d.types.pe,r,w))?;
        let mut cil=vec![0x16,0x28];
        cil.extend(method.token.to_le_bytes()); cil.push(0x2a);
        let bound=d.vm.shared_runtime().lock()?.define_scalar_il(0,true,1,cil)?;
        Ok(Some((bound,runtime_type)))
    }
    fn ordinary_delegate(&mut self,va:u64,owner:u32,slot:u32)->Result<Option<MethodHandle>>{
        let d=&mut self.domain;
        d.objects.ordinary_delegate(&mut d.vm,&d.types,va,owner,slot)
    }
    fn virtual_delegate(&mut self,va:u64,delegate:u32,owner:u32,slot:usize)->Result<Option<MethodHandle>>{
        let d=&mut self.domain;
        d.objects.virtual_delegate(&mut d.vm,&d.types,va,delegate,owner,slot)
    }
    fn virtual_getter(&mut self, owner:u32, slot:usize) -> Result<(MethodHandle,u32)> {
        let d=&mut self.domain;
        let index=d.metadata.virtual_method(owner,slot)?;
        let def=d.types.method_definition(index)?;
        ensure!(def.parameters.is_empty() && def.flags & 0x450 == 0x40 && def.method_arity == 0 && def.class_arity == 0, "unsupported virtual method signature");
        let table=il2cpp_code::module_table(&d.types.pe,d.types.arch,def.image)?;
        let (rva,_) = il2cpp_code::method_body(&d.types.pe,table,def.image,def.token)?;
        let target=d.types.pe.image_base()+u64::from(rva);
        let declared=def.owner;
        let (method,returned)=self.instance_method(target,declared,&[],true)?.context("unresolved virtual method")?;
        let returned=returned.context("virtual getter must return a managed object")?;
        // Permit an inherited implementation only if this concrete object's
        // own registered slot selects that very MethodDef.
        let d=&mut self.domain;
        let compatible=(0..d.metadata.type_count() as u32).filter(|&ty|d.metadata.virtual_method(ty,slot).ok()==Some(index)).collect();
        let guarded=d.objects.virtual_call(&mut d.vm, owner,compatible,method)?;
        Ok((guarded,returned))
    }
    fn scalar_field(&mut self, owner: u32, offset: u32, width: u8,write:bool) -> Result<MethodHandle> {
        let d = &mut self.domain;
        d.objects
            .scalar_field(&mut d.vm, &d.types, owner, offset, width, write)
    }
    fn create_array_pool(&mut self, va: u64, method: u32) -> Result<Option<(MethodHandle, u32)>> {
        let d = &mut self.domain;
        d.objects.create_array_pool(&mut d.vm, &d.types, va, method)
    }
    fn table_constructor(
        &mut self,
        va: u64,
        class: u32,
        method: u32,
    ) -> Result<Option<MethodHandle>> {
        let d = &mut self.domain;
        let crate::UsageIdentity::GenericClass { type_def, .. } =
            crate::RuntimeMetadata::describe(&d.types, class)?
        else {
            return Ok(None);
        };
        let (image, ns, name, _) = d.metadata.layout_owner(type_def)?;
        if (image, ns, name)
            != (
                "MessagePack.dll",
                "MessagePack.Internal",
                "ThreadsafeTypeKeyHashTable`1",
            )
        {
            return Ok(None);
        }
        let owner = d.metadata.named_type("mscorlib", "System", "Object")?;
        let init = d.link_initializer(owner, self.callers)?;
        let monitor = d
            .objects
            .allocator(&mut d.vm, &d.types, owner, init.method)?;
        d.objects
            .table_constructor(&mut d.vm, &d.types, va, class, method, monitor)
    }
    fn factory_constructor(
        &mut self,
        va: u64,
        class: u32,
        method: u32,
    ) -> Result<Option<MethodHandle>> {
        let d = &mut self.domain;
        let crate::UsageIdentity::GenericClass { type_def, .. } =
            crate::RuntimeMetadata::describe(&d.types, class)?
        else {
            return Ok(None);
        };
        let (image, ns, name, _) = d.metadata.layout_owner(type_def)?;
        if (image, ns, name) != ("mscorlib.dll", "System", "Lazy`1") {
            return Ok(None);
        }
        let owner = d.metadata.named_type("mscorlib", "System", "Object")?;
        let init = d.link_initializer(owner, self.callers)?;
        let monitor = d
            .objects
            .allocator(&mut d.vm, &d.types, owner, init.method)?;
        d.objects
            .link_lazy_constructor(&mut d.vm, &d.types, va, class, method, &monitor)
    }
    fn delegate_constructor(
        &mut self,
        va: u64,
        class: u32,
        ctor: u32,
        target: u32,
    ) -> Result<Option<MethodHandle>> {
        let d = &mut self.domain;
        d.objects.link_delegate(
            &mut d.vm,
            &d.types,
            d.burst.metadata(),
            va,
            class,
            ctor,
            target,
        )
    }
    fn set_method(
        &mut self,
        va: u64,
        class: u32,
        method: u32,
        has_item: bool,
    ) -> Result<Option<MethodHandle>> {
        let d = &mut self.domain;
        if !has_item && let Some(m)=d.objects.list_constructor(&mut d.vm,&d.types,va,class,method)?{return Ok(Some(m))}
        if !has_item
            && let Some(ctor) = d
                .objects
                .stack_constructor(&mut d.vm, &d.types, va, class, method)?
        {
            return Ok(Some(ctor));
        }
        d.objects
            .link_set(&mut d.vm, &d.types, va, class, method, has_item)
    }
    fn cold_exception(&mut self,rva:u32)->Result<Option<MethodHandle>> {
        self.domain.exception_guard(rva,"InvalidOperationException")
    }
    fn null_throw_block(&mut self, rva: u32) -> Result<Option<MethodHandle>> {
        if crate::vector_code::throwable(&self.domain.types.pe, rva, b"NullReferenceException\0")
            .is_err()
        {
            return self.domain.exception_guard(rva,"ArgumentNullException");
        }
        let vm = &mut self.domain.vm;
        if vm.nonnull.is_none() {
            vm.nonnull = Some(vm.shared_runtime().lock()?.define_scalar_callback(
                1,
                false,
                std::sync::Arc::new(|_, args| {
                    if args[0].as_i32()? == 0 {
                        return Err(crate::clr::Error::Managed {
                            type_name: "System.NullReferenceException".into(),
                            message: "null IL2CPP receiver".into(),
                            stack_trace: vec![],
                        });
                    }
                    Ok(None)
                }),
            )?);
        }
        Ok(vm.nonnull.clone())
    }
    fn empty_constructor(&mut self, va: u64, class_slot: u32, method_slot: u32) -> Result<bool> {
        crate::managed_objects::empty_constructor(&self.domain.types, va, class_slot, method_slot)
    }
    fn vector_allocator(
        &mut self,
        va: u64,
        slot: u32,
    ) -> Result<Option<(crate::clr::MethodHandle, u32)>> {
        let Some(element) = crate::vector_code::allocation(&self.domain.types, va, slot)? else {
            return Ok(None);
        };
        Ok(Some((
            self.vector_method(element, crate::managed_objects::VectorOp::New)?,
            element,
        )))
    }
    fn vector_method(
        &mut self,
        element: u32,
        op: crate::managed_objects::VectorOp,
    ) -> Result<crate::clr::MethodHandle> {
        let d = &mut self.domain;
        d.objects.link_vector(&mut d.vm, &d.types, element, op)
    }
    fn linq_method(
        &self,
        va: u64,
        slot: u32,
    ) -> Result<Option<(crate::managed_objects::VectorOp, u32)>> {
        crate::vector_code::linq(&self.domain.types, va, slot)
    }
    fn literal_initializer(&mut self, va: u64, arg: u64) -> Result<Option<(MethodHandle, u32)>> {
        let d = &mut self.domain;
        if d.types.arch != il2cpp_code::Architecture::Amd64
            || d.metadata.version() != 27
            || !crate::runtime_metadata::is_initialize_thunk(&d.types.pe, va)
        {
            return Ok(None);
        }
        let slot = u32::try_from(
            arg.checked_sub(d.types.pe.image_base())
                .context("metadata argument outside guest image")?,
        )?;
        let crate::UsageIdentity::StringLiteral { index } =
            crate::RuntimeMetadata::describe(&d.types, slot)?
        else {
            return Ok(None);
        };
        crate::runtime_metadata::literal_resolver(&d.types, va)?;
        let (method, owner) = d.objects.literal(&mut d.vm, &d.types, slot, index, true)?;
        Ok(Some((method, owner)))
    }
    fn vector_element_type(&self, element: u32) -> Result<crate::UsageIdentity> {
        crate::managed_objects::ref_identity(&self.domain.types, element)
    }
    fn vector_store(
        &self,
        rva: u32,
        bytes: &[u8],
        array: usize,
        value: usize,
        null_guard: bool,
    ) -> Result<crate::vector_code::StoreSequence> {
        crate::vector_code::checked_store(&self.domain.types, rva, bytes, array, value, null_guard)
    }
    fn immediate_return(&mut self, va: u64) -> Result<bool> {
        let d = &mut self.domain;
        let Ok(rva) = u32::try_from(
            va.checked_sub(d.types.pe.image_base())
                .context("call outside image")?,
        ) else {
            return Ok(false);
        };
        let body = crate::burst_delegate::executable(&d.types.pe, rva, 3)?;
        if !body.starts_with(&[0xc3]) && body != [0xc2, 0, 0] {
            return Ok(false);
        }
        Ok(d.call_index()?.contains(va))
    }

    fn inline_static_barrier(&self, rva: u32, slot: u32) -> Result<Option<usize>> {
        crate::vector_code::inline_static_barrier(&self.domain.types, rva, slot)
    }
    fn is_barrier(&self, va: u64) -> bool {
        crate::array_empty::is_write_barrier(&self.domain.types, va)
    }

    fn empty_array(&mut self, va: u64, slot: u32) -> Result<(crate::clr::MethodHandle, u32)> {
        let d = &mut self.domain;
        let element = crate::array_empty::element(&d.types, slot, va)?
            .context("unrecognized closed generic native call")?;
        Ok((d.objects.link_empty(&mut d.vm, &d.types, element)?, element))
    }
    fn class(
        &mut self,
        request: native_image::ClassRequest<'_>,
    ) -> Result<native_image::ClassBinding> {
        self.domain.link_class(request, self.callers)
    }
}

impl<'m, 'p> Domain<'m, 'p> {
    pub fn new(metadata: &Metadata<'m>, image: &'p [u8]) -> Result<Self> {
        let burst = crate::burst_delegate::Bindings::default();
        let mut vm = ImageRuntime::new(RuntimeConfig {
            max_steps: Some(8192),
            ..Default::default()
        });
        vm.metadata = burst.metadata().clone();
        Ok(Self {
            metadata: *metadata,
            modules: HashMap::new(),
            types: RegisteredTypes::parse(metadata, image)?,
            methods: HashMap::new(),
            instance_methods: Default::default(),
            objects: Default::default(),
            closed_statics: Default::default(),
            statics: Default::default(),
            pending_constructors: HashMap::new(),
            unity_api: Default::default(),
            unity_objects: Default::default(),
            burst,
            direct: Default::default(),
            call_targets: None,
            vm,
        })
    }

    pub fn shared_runtime(&self) -> crate::clr::SharedRuntime {
        self.vm.shared_runtime()
    }

    pub fn compiled_count(&self) -> usize {
        self.methods.len()
            + self.burst.plans()
            + self.direct.plan_count()
            + self.unity_api.plan_count()
    }

    fn resolve_token(&mut self, image: &str, token: u32) -> Result<&Compiled> {
        self.resolve_at_depth(image, token, &mut Vec::new())
    }

    fn resolve_at_depth(
        &mut self,
        image: &str,
        token: u32,
        callers: &mut Vec<(String, u32)>,
    ) -> Result<&Compiled> {
        let key = (
            image.strip_suffix(".dll").unwrap_or(image).to_owned(),
            token,
        );
        if !self.methods.contains_key(&key) {
            ensure!(self.methods.len() < 8192, "IL2CPP method cache full");
            let module = match self.modules.entry(key.0.clone()) {
                std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                std::collections::hash_map::Entry::Vacant(e) => *e.insert(
                    il2cpp_code::module_table(&self.types.pe, self.types.arch, image)?,
                ),
            };
            let (rva, bytes) = il2cpp_code::method_body(&self.types.pe, module, image, token)?;
            if bytes.first() == Some(&0xe9)
                && let Some(compiled) = self.processor_count(image, token, rva)?
            {
                self.methods.insert(key.clone(), compiled);
                return Ok(&self.methods[&key]);
            }
            let signature = match self.types.static_signature(image, token) {
                Ok(signature) => signature,
                Err(_) if crate::native_component::candidate(&self.types, bytes) => {
                    let (signature, method) = crate::native_component::link(
                        &self.types,
                        &self.vm,
                        image,
                        token,
                        rva,
                        bytes,
                    )
                    .with_context(|| {
                        format!("{image} MethodDef {token:#010x} P/Invoke RVA {rva:#x}")
                    })?;
                    self.methods
                        .insert(key.clone(), Compiled { method, signature });
                    return Ok(&self.methods[&key]);
                }
                Err(error) => return Err(error),
            };
            ensure!(
                callers.len() < 32 && !callers.contains(&key),
                "recursive or excessively deep IL2CPP static call at {image} token {token:#010x}"
            );
            callers.push(key.clone());
            let body = native_image::lift_with_classes(
                self.types.arch,
                bytes,
                self.types.pe.image_base(),
                rva,
                &signature,
                &mut MethodResolver {
                    domain: self,
                    callers,
                },
            );
            callers.pop();
            let compiled = body
                .and_then(|body| {
                    self.vm.install(&signature, body, |rva, write| {
                        module_byte(&self.types.pe, rva, write)
                    })
                })
                .with_context(|| format!("{image} MethodDef {token:#010x} entry RVA {rva:#x}"));
            if let Some(cell) = self.pending_constructors.remove(&key) {
                cell.finish_link(
                    compiled
                        .as_ref()
                        .cloned()
                        .map_err(|e| anyhow::anyhow!("{e:#}")),
                )?;
            }
            let handle = compiled?;
            self.methods.insert(
                key.clone(),
                Compiled {
                    method: handle,
                    signature,
                },
            );
        }
        Ok(&self.methods[&key])
    }

    fn link_native_call(
        &mut self,
        va: u64,
        argument: Option<u64>,
        callers: &mut Vec<(String, u32)>,
    ) -> Result<native_image::CallTarget> {
        if let Some(argument) = argument {
            if self.types.arch == il2cpp_code::Architecture::Amd64
                && ((self.metadata.version() == 27
                    && crate::runtime_metadata::is_initialize_thunk(&self.types.pe, va))
                    || crate::runtime_metadata::is_v29_initialize(&self.types, va))
            {
                let slot = argument
                    .checked_sub(self.types.pe.image_base())
                    .and_then(|n| u32::try_from(n).ok())
                    .context("metadata argument outside guest image")?;
                return self.vm.link_metadata(&self.types, slot);
            }
        }
        let (owner, target) = self.callee_token(va)?;
        let callee = self
            .resolve_at_depth(owner, target, callers)
            .with_context(|| format!("callee {owner} MethodDef {target:#010x}"))?;
        Ok(native_image::CallTarget {
            method: callee.method.clone(),
            signature: callee.signature.clone(),
        })
    }

    fn link_class(
        &mut self,
        request: native_image::ClassRequest<'_>,
        callers: &mut Vec<(String, u32)>,
    ) -> Result<native_image::ClassBinding> {
        use native_image::{ClassBinding as B, ClassRequest as R};
        if let R::Reference { address, write } = request {
            let owner = match address.owner {
                native_image::FieldOwner::Vector(_) => anyhow::bail!("unexpected CLR vector field"),
                native_image::FieldOwner::Definition(owner) => owner,
                native_image::FieldOwner::ClassSlot(slot) => {
                    let id = crate::RuntimeMetadata::describe(&self.types, slot)?;
                    if let crate::UsageIdentity::GenericClass {
                        type_def,
                        arguments,
                    } = &id
                        && let [arg] = arguments.as_slice()
                    {
                        ensure!(
                            address.receiver.is_none(),
                            "unexpected closed static receiver"
                        );
                        if self.metadata.version()==27 && *type_def==self.metadata.named_type("mscorlib","System","EmptyArray`1")? {
                            ensure!(!write && address.offset==0,"invalid access to EmptyArray.Value");
                            crate::array_empty::verify_cache(&self.types,*type_def,*arg)?;
                            let method=self.objects.read_initialized_empty(&mut self.vm,*arg)?;
                            return Ok(B::Reference{method,owner:None,element:Some(*arg)})
                        }
                        let owner = self.types.class_definition(*arg)?;
                        let method = self
                            .closed_cells(*type_def, *arg)?
                            .reference(address.offset, write)?;
                        return Ok(B::Reference {
                            method,
                            owner: Some(owner),
                            element: None,
                        });
                    }
                    let crate::UsageIdentity::Class { type_def } = id else {
                        anyhow::bail!("unsupported static reference owner")
                    };
                    type_def
                }
            };
            let static_field = address.receiver.is_none();
            let method = self.objects.link_ref_field(
                &mut self.vm,
                &self.types,
                owner,
                address.offset,
                static_field,
                write,
            )?;
            let layout = self.types.class_layout(owner)?;
            let ty = if static_field {
                Some(layout.static_field_at(address.offset)?)
            } else {
                layout.fields.iter().find(|f| {
                    f.storage
                        == crate::class_layout::FieldStorage::Instance {
                            offset: address.offset,
                        }
                })
            };
            let owner = ty
                .filter(|f| f.type_tag == 0x12)
                .map(|f| self.types.class_definition(f.type_index))
                .transpose()?;
            let element = if let Some(f) = ty.filter(|f| f.type_tag == 0x1d) {
                let crate::UsageIdentity::VectorClass { element } =
                    self.types.class_identity(f.type_index)?
                else {
                    anyhow::bail!("invalid IL2CPP vector field")
                };
                Some(element)
            } else {
                None
            };
            return Ok(B::Reference {
                method,
                owner,
                element,
            });
        }
        let slot = match request {
            R::Reference { .. } => unreachable!(),
            R::Load(slot)
            | R::Initialize { slot, .. }
            | R::FloatField { slot, .. }
            | R::Wide { slot, .. }
            | R::Field { slot, .. } => slot,
        };
        let identity = crate::RuntimeMetadata::describe(&self.types, slot)?;
        if matches!(request, R::Load(_)) {
            if let crate::UsageIdentity::StringLiteral { index } = identity {
                let (method, owner) =
                    self.objects
                        .literal(&mut self.vm, &self.types, slot, index, false)?;
                return Ok(B::LiteralLoad { method, owner });
            }
            let is_type = matches!(identity,crate::UsageIdentity::Type{..});
            let method = matches!(identity, crate::UsageIdentity::Method { .. });
            let load = self.statics.load(&mut self.vm, slot, identity)?;
            return Ok(if is_type {B::DescriptorLoad(load)} else if method {
                B::MethodLoad(load)
            } else {
                B::ClassLoad(load)
            });
        }
        if self.metadata.version()==27 && let crate::UsageIdentity::GenericClass{type_def,arguments}=&identity
            && *type_def==self.metadata.named_type("mscorlib","System","EmptyArray`1")?
            && let [arg]=arguments[..] {
            crate::array_empty::verify_cache(&self.types,*type_def,arg)?;
            match request {
                R::Wide { offset:0,..} => return Ok(B::Wide(None)),
                R::Initialize{bytes,pc,..} => {
                    let guard=crate::class_init::decode(bytes,pc,crate::class_init::helper_va(&self.types)?)?.context("invalid EmptyArray initialization guard")?;
                    let create=self.objects.link_empty(&mut self.vm,&self.types,arg)?;
                    let action=self.vm.shared_runtime().lock()?.define_scalar_callback(0,false,std::sync::Arc::new(move |rt,_|{
                        rt.invoke_preserving_exception(create.clone(),&[])?;
                        Ok(None)
                    }))?;
                    return Ok(B::Initialize(guard,action))
                }
                _=>anyhow::bail!("invalid EmptyArray static storage access"),
            }
        }
        if let crate::UsageIdentity::GenericClass {
            type_def,
            arguments,
        } = &identity
            && let [arg] = arguments.as_slice()
            && let R::Field { offset, width, .. } = request
        {
            return Ok(B::Field(
                self.closed_cells(*type_def, *arg)?.byte(offset, width)?,
            ));
        }
        let crate::UsageIdentity::Class { type_def: owner } = identity else {
            anyhow::bail!("unsupported static storage for {identity:?}");
        };
        match request {
            R::Load(_) | R::Reference { .. } => unreachable!(),
            R::FloatField { offset, .. } => {
                let layout = self.types.class_layout(owner)?;
                let field = layout.static_field_at(offset)?;
                ensure!(
                    field.type_tag == 0x0d && field.width == Some(8) && field.type_modifiers == 0,
                    "MOVSD requires a Double field"
                );
                Ok(B::Wide(Some(self.statics.wide_field(&mut self.vm, field)?)))
            }
            R::Wide { offset, .. } => {
                let layout = self.types.class_layout(owner)?;
                let field = layout.static_field_at(offset)?;
                Ok(B::Wide(if self.types.integral_qword(field)? {
                    Some(self.statics.wide_field(&mut self.vm, field)?)
                } else {
                    None
                }))
            }
            R::Field { offset, width, .. } => {
                let layout = self.types.class_layout(owner)?;
                let field = layout.static_field_at(offset)?;
                let token = self
                    .statics
                    .field(&mut self.vm, field, width)
                    .with_context(|| {
                        format!(
                            "{}.{} at static offset {offset:#x}",
                            layout.name, field.name
                        )
                    })?;
                Ok(B::Field(token))
            }
            R::Initialize { bytes, pc, .. } => {
                let helper = crate::class_init::helper_va(&self.types)?;
                let guard = crate::class_init::decode(bytes, pc, helper)?
                    .context("unsupported native class initialization guard")?;
                let entry = self.link_initializer(owner, callers)?;
                Ok(B::Initialize(guard, entry.method))
            }
        }
    }

    fn link_initializer(
        &mut self,
        owner: u32,
        callers: &mut Vec<(String, u32)>,
    ) -> Result<crate::class_statics::Initializer> {
        let constructor = self.types.class_initializer(owner)?;
        let entry = self.statics.initializer(&mut self.vm, owner)?;
        if let Some(cctor) = constructor {
            if let Some(cell) = entry.begin_link()? {
                let method = self.types.method_definition(cctor.method_def)?;
                let key = (
                    method.image.trim_end_matches(".dll").to_owned(),
                    cctor.token,
                );
                if callers.contains(&key) {
                    // An explicitly called .cctor can itself use newobj
                    // or request its own guard before its CIL exists.
                    self.pending_constructors.insert(key, cell);
                    return Ok(entry);
                }
                let target = self
                    .resolve_at_depth(method.image, cctor.token, callers)
                    .map(|c| c.method.clone())
                    .with_context(|| {
                        format!(
                            "link {}.{} static constructor",
                            method.namespace, method.class
                        )
                    });
                cell.finish_link(target)?;
            }
        } else {
            entry.no_constructor()?;
        }
        Ok(entry)
    }
    fn callee_token(&mut self, va: u64) -> Result<(&'m str, u32)> {
        self.call_index()?.lookup(va)
    }
    fn call_index(&mut self) -> Result<&il2cpp_code::CallIndex<'m>> {
        if self.call_targets.is_none() {
            self.call_targets = Some(il2cpp_code::CallIndex::build(
                &self.metadata,
                &self.types.pe,
                self.types.arch,
            )?);
        }
        self.call_targets
            .as_ref()
            .context("missing native call index")
    }

    pub fn invoke_static(
        &mut self,
        image: &str,
        ns: &str,
        class: &str,
        method: &str,
        args: &[i32],
    ) -> Result<Option<i32>> {
        let token = self.metadata.static_method_token_with_arity(
            image,
            ns,
            class,
            method,
            args.len().try_into()?,
        )?;
        self.invoke_static_token(image, token, args)
            .with_context(|| format!("{image}!{class}::{method}"))
    }

    /// Invoke an image-local MethodDef, including one of several overloads
    /// with the same arity. Only signatures verified from registration qualify.
    pub fn invoke_static_token(
        &mut self,
        image: &str,
        token: u32,
        args: &[i32],
    ) -> Result<Option<i32>> {
        if let Some(result) = self.unity_api.try_invoke(
            &mut self.unity_objects,
            &self.types,
            &mut self.vm,
            image,
            token,
            args,
        )? {
            return Ok(result);
        }
        if args.is_empty() && self.try_burst_initializer(image, token)? {
            return Ok(None);
        }
        let compiled = self.resolve_token(image, token)?;
        ensure!(
            compiled.signature.parameters.len() == args.len(),
            "IL2CPP argument count mismatch"
        );
        for (ty, arg) in compiled.signature.parameters.iter().zip(args) {
            ensure!(
                *ty != Primitive::Bool || matches!(arg, 0 | 1),
                "noncanonical boolean argument"
            );
        }
        let handle = compiled.method.clone();
        let values: Vec<_> = args.iter().copied().map(Value::I32).collect();
        self.vm
            .invoke(handle, &values)?
            .map(|v| Ok(v.as_i32()?))
            .transpose()
    }

    fn try_burst_initializer(&mut self, image: &str, token: u32) -> Result<bool> {
        if self.types.arch != il2cpp_code::Architecture::Amd64 || self.metadata.version() != 27 {
            return Ok(false);
        }
        let key = (
            image.strip_suffix(".dll").unwrap_or(image).to_string(),
            token,
        );
        if self.methods.contains_key(&key) {
            return Ok(false);
        }
        if !self.burst.cached(&key) {
            let sig = self.types.static_signature(image, token)?;
            if sig.result != Primitive::Void || !sig.parameters.is_empty() {
                return Ok(false);
            }
            let module = match self.modules.entry(key.0.clone()) {
                std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                std::collections::hash_map::Entry::Vacant(e) => *e.insert(
                    il2cpp_code::module_table(&self.types.pe, self.types.arch, image)?,
                ),
            };
            let (rva, code) = il2cpp_code::method_body(&self.types.pe, module, image, token)?;
            if self.direct.try_initialize(
                &key,
                &self.types,
                module,
                &sig,
                rva,
                code,
                &mut self.burst,
                &mut self.vm,
            )? {
                return Ok(true);
            }
            if !self
                .burst
                .prepare(&key, &self.types, module, &sig, rva, code, &mut self.vm)?
            {
                return Ok(false);
            }
        }
        self.burst.execute(&key, &mut self.vm, &self.types)?;
        Ok(true)
    }

    pub(crate) fn initialize(
        &mut self,
        image: &str,
        ns: &str,
        class: &str,
        name: &str,
    ) -> Result<()> {
        let token = self.metadata.static_method_token(image, ns, class, name)?;
        ensure!(
            self.types.static_signature(image, token)?.result == Primitive::Void,
            "Unity initializer must return void"
        );
        ensure!(
            self.invoke_static_token(image, token, &[])?.is_none(),
            "Unity initializer returned a value"
        );
        Ok(())
    }
}

type ImageDomain<'a> = Domain<'a, 'a>;

struct PlayerImage {
    directory: Option<crate::metadata::player_directory::Directory>,
    metadata: Vec<u8>,
    native: Vec<u8>,
}

self_cell::self_cell!(
    struct Resident {
        owner: PlayerImage,
        #[not_covariant]
        dependent: ImageDomain,
    }
);

/// A loaded IL2CPP image with owned original bytes, registration tables and
/// a CLR that persists across calls. Dropping it releases this session.
pub struct LoadedModule(Resident);

impl LoadedModule {
    pub fn load(mut metadata: Vec<u8>, native: Vec<u8>) -> Result<Self> {
        let directory = crate::metadata::player_directory::read(&mut metadata, &native)?;
        let resident = Resident::try_new(
            PlayerImage {
                metadata,
                native,
                directory,
            },
            |files| {
                let tables = match &files.directory {
                    Some(d) => d.metadata(&files.metadata)?,
                    None => Metadata::parse(&files.metadata)?,
                };
                Domain::new(&tables, &files.native)
            },
        )?;
        Ok(Self(resident))
    }

    #[cfg(test)]
    pub(crate) fn vector(&self, object: crate::clr::ObjectRef) -> Result<(u32, usize)> {
        self.0.with_dependent(|_, d| d.objects.vector(object))
    }
    #[cfg(test)]
    pub(crate) fn vector_elements(&self, element: u32, length: usize) -> Result<Vec<Vec<i32>>> {
        self.0.with_dependent(|_, d| {
            let shared = d.vm.shared_runtime();
            let runtime = shared.lock()?;
            d.objects.vector_elements(&runtime, element, length)
        })
    }
    #[cfg(test)]
    pub(crate) fn run_class_guard(&mut self, owner: u32) -> Result<()> {
        self.0.with_dependent_mut(|_, d| {
            let init = d.link_initializer(owner, &mut Vec::new())?;
            d.vm.invoke(init.method, &[])?;
            Ok(())
        })
    }

    #[cfg(test)]
    pub(crate) fn static_scalar(&self, owner: u32, field: u32) -> Result<Option<i32>> {
        self.0
            .with_dependent(|_, d| d.statics.scalar_value(&d.vm, owner, field))
    }
    #[cfg(test)]
    pub(crate) fn static_qword(&self, owner: u32, field: u32) -> Result<Option<u64>> {
        Ok(self
            .0
            .with_dependent(|_, d| d.statics.wide_value(owner, field)))
    }

    #[cfg(test)]
    pub(crate) fn static_reference(&self, owner: u32, field: u32) -> Result<Option<i32>> {
        self.0
            .with_dependent(|_, d| d.objects.static_reference(owner, field))
    }
    #[cfg(test)]
    pub(crate) fn managed_instances(&self, owner: u32) -> Result<Vec<i32>> {
        self.0.with_dependent(|_, d| d.objects.instances(owner))
    }
    #[cfg(test)]
    pub(crate) fn inspect_managed_instance(
        &self,
        handle: i32,
    ) -> Result<crate::managed_objects::InstanceSnapshot> {
        self.0.with_dependent(|_, d| {
            let runtime = d.vm.shared_runtime();
            let clr = runtime.lock()?;
            d.objects.inspect(&clr, handle)
        })
    }
    pub fn shared_runtime(&self) -> crate::clr::SharedRuntime {
        self.0.with_dependent(|_, domain| domain.shared_runtime())
    }

    /// Static delegate published by an IL2CPP initializer, addressed by the
    /// owning global TypeDef row and the original image-local FieldDef token.
    pub fn static_delegate(
        &self,
        owner: u32,
        field: u32,
    ) -> Option<&crate::burst_delegate::StaticDelegate> {
        self.0
            .with_dependent(|_, domain| domain.burst.target(owner, field))
    }

    /// Current value of a generated Burst direct-call static pointer field.
    pub fn direct_static_pointer(&self, owner: u32, field: u32) -> Option<u64> {
        self.0
            .with_dependent(|_, domain| domain.direct.static_pointer(owner, field))
    }

    pub fn burst_compiler(&self) -> Option<&crate::burst_delegate::CompilerState> {
        self.0.with_dependent(|_, domain| domain.burst.compiler())
    }

    /// Set the effective pipeline selected by the original quality and graphics settings.
    /// None represents an explicitly empty serialized PPtr; before this call
    /// the installed player's pipeline selection is unknown.
    pub fn set_render_pipeline(
        &mut self,
        asset: Option<crate::unity_objects::RenderPipelineAsset>,
    ) -> Result<()> {
        self.0
            .with_dependent_mut(|_, d| d.unity_objects.set_pipeline(&d.types, asset))
    }
    pub fn set_xr_displays(
        &mut self,
        displays: Vec<crate::unity_objects::XrDisplay>,
    ) -> Result<()> {
        self.0
            .with_dependent_mut(|_, d| d.unity_objects.set_displays(displays))
    }
    /// None until HDRP's XRSystem static display list is constructed.
    pub fn xr_display_list(&self) -> Option<&[u64]> {
        self.0.with_dependent(|_, d| {
            d.unity_objects
                .hdrp
                .as_ref()
                .map(|s| s.display_list.as_slice())
        })
    }
    pub fn xr_displays(&self) -> &[crate::unity_objects::XrDisplay] {
        self.0.with_dependent(|_, d| d.unity_objects.displays())
    }
    pub fn compiled_count(&self) -> usize {
        self.0.with_dependent(|_, domain| domain.compiled_count())
    }

    pub fn invoke_static(
        &mut self,
        image: &str,
        ns: &str,
        class: &str,
        method: &str,
        args: &[i32],
    ) -> Result<Option<i32>> {
        self.0
            .with_dependent_mut(|_, domain| domain.invoke_static(image, ns, class, method, args))
    }

    pub fn invoke_static_token(
        &mut self,
        image: &str,
        token: u32,
        args: &[i32],
    ) -> Result<Option<i32>> {
        self.0
            .with_dependent_mut(|_, domain| domain.invoke_static_token(image, token, args))
    }

    pub fn initialize(&mut self, image: &str, ns: &str, class: &str, name: &str) -> Result<()> {
        self.0
            .with_dependent_mut(|_, domain| domain.initialize(image, ns, class, name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT"]
    fn conditional_metadata_calls_from_an_unrelated_assembly_publish_only_when_reached()
    -> Result<()> {
        let root = PathBuf::from(std::env::var_os("ROOM_GIRL_ROOT").context("ROOM_GIRL_ROOT")?);
        let mut image = fs::read(root.join("GameAssembly.dll"))?;
        let metadata =
            fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        // Substitute only this test caller in memory. The helper, method and
        // type tables, and encoded target slot come from the unmodified PE.
        let entry = 0x8186a0;
        let slot = 0x34aec98;
        let guard = 0x3514549;
        let pe = crysirror_resource::pe::PeData::parse_with_file_limit(
            &image,
            il2cpp_code::PLAYER_IMAGE_LIMIT,
        )?;
        let sec = pe
            .sections()
            .iter()
            .find(|s| il2cpp_code::within_section(s, entry, 60))
            .context("caller section")?;
        let start = (sec.file_offset + entry - sec.rva) as usize;
        let mut bytes = vec![0x48, 0x83, 0xec, 40];
        let rel = |body: &mut Vec<u8>, op: &[u8], dest: u32, suffix: &[u8]| {
            body.extend(op);
            let next = entry + body.len() as u32 + 4 + suffix.len() as u32;
            body.extend(dest.wrapping_sub(next).to_le_bytes());
            body.extend(suffix);
        };
        rel(&mut bytes, &[0x80, 0x3d], guard, &[0]);
        bytes.extend([0x75, 12]);
        rel(&mut bytes, &[0xc6, 5], guard, &[1]);
        bytes.extend([0x48, 0x83, 0xc4, 40, 0xc3]);
        rel(&mut bytes, &[0x48, 0x8d, 0x0d], slot, &[]);
        rel(&mut bytes, &[0xe8], 0x384930, &[]);
        bytes.extend([0x48, 0x83, 0xc4, 40, 0xc3]);
        image[start..start + bytes.len()].copy_from_slice(&bytes);
        let mut player = LoadedModule::load(metadata, image)?;
        let read = |module: &LoadedModule| {
            module
                .0
                .with_dependent(|_, d| d.burst.metadata().resolved_slot(slot))
        };
        let invoke = |module: &mut LoadedModule| {
            module.invoke_static_token(
                "Unity.RenderPipelines.HighDefinition.Runtime",
                0x060010b7,
                &[],
            )
        };
        invoke(&mut player)?;
        assert_eq!(read(&player), None);
        invoke(&mut player)?;
        let published = read(&player).context("helper did not publish")?;
        invoke(&mut player)?;
        assert_eq!(read(&player), Some(published));
        player.0.with_dependent(|_, d| -> Result<()> {
            ensure!(
                d.burst.metadata().lookup(published)?.identity
                    == crate::UsageIdentity::Class { type_def: 10328 },
                "wrong metadata identity"
            );
            Ok(())
        })?;
        Ok(())
    }

    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT"]
    fn installed_methods_lift_on_first_call_and_execute_in_clr() -> Result<()> {
        let root = PathBuf::from(std::env::var_os("ROOM_GIRL_ROOT").context("ROOM_GIRL_ROOT")?);
        let image = fs::read(root.join("GameAssembly.dll"))?;
        let bytes = fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        let mut domain = LoadedModule::load(bytes, image)?;
        assert_eq!(domain.compiled_count(), 0);
        for (a, b) in [(7i32, 11i32), (-1, 0), (i32::MAX, i32::MIN)] {
            assert_eq!(
                domain.invoke_static("mscorlib", "System", "Array", "CombineHashCodes", &[a, b])?,
                Some(a.wrapping_mul(33) ^ b)
            );
        }
        assert_eq!(
            domain.invoke_static_token("mscorlib.dll", 0x0600039c, &[2, 3])?,
            Some(65)
        );
        assert!(
            domain
                .invoke_static_token("mscorlib.dll", 0x0600039c, &[2])
                .is_err()
        );
        assert_eq!(domain.compiled_count(), 1);
        assert_eq!(
            domain.invoke_static(
                "Unity.Collections",
                "Unity.Collections",
                "CollectionHelper",
                "AssumePositive",
                &[41]
            )?,
            Some(41)
        );
        assert_eq!(domain.compiled_count(), 2);
        assert!(domain.burst_compiler().is_none());
        assert!(domain.static_delegate(10328, 0x040001f8).is_none());
        domain.initialize(
            "Unity.Collections",
            "Unity.Collections",
            "xxHash3",
            "Initialize",
        )?;
        let original64 = domain
            .static_delegate(10328, 0x040001f8)
            .cloned()
            .context("missing Hash64 delegate")?;
        let original128 = domain
            .static_delegate(10328, 0x040001f9)
            .cloned()
            .context("missing Hash128 delegate")?;
        assert_eq!(
            (
                original64.image.as_str(),
                original64.token,
                original64.delegate_class
            ),
            ("Unity.Collections.dll", 0x060000bf, 10322)
        );
        assert_eq!(
            (
                original128.image.as_str(),
                original128.token,
                original128.delegate_class
            ),
            ("Unity.Collections.dll", 0x060000c0, 10323)
        );
        let compiler = domain.burst_compiler().context("missing Burst compiler")?;
        assert!(
            compiler.force_disable_compilation
                && compiler.is_global
                && compiler.enable_safety_checks
        );
        assert!(!compiler.enable_compilation && !compiler.job_compiler_enabled);
        assert_eq!(compiler.dummy_method_token, 0x06000010);
        assert_eq!(
            domain.invoke_static_token("Unity.Collections.dll", 0x060000be, &[])?,
            None
        );
        assert_eq!(domain.static_delegate(10328, 0x040001f8), Some(&original64));
        assert_eq!(
            domain.static_delegate(10328, 0x040001f9),
            Some(&original128)
        );
        assert_eq!(domain.compiled_count(), 3);
        Ok(())
    }
}

#[cfg(test)]
mod inline_instance_tests {
    use super::*;
    use crate::{managed_objects::FieldValue, native_image::Resolver};
    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT; runs the retail WithResolver and virtual Clone bodies"]
    fn installed_options_clone_preserves_security_and_pool_but_changes_resolver() -> Result<()> {
        let root=std::path::PathBuf::from(std::env::var("ROOM_GIRL_ROOT")?);
        let bytes=std::fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        let image=std::fs::read(root.join("GameAssembly.dll"))?;
        let meta=Metadata::parse(&bytes)?;
        let mut d=Domain::new(&meta,&image)?;
        d.invoke_static_token("MessagePack.dll",0x0600016e,&[])?;
        let composite=meta.named_type("MessagePack","MessagePack.Resolvers","StaticCompositeResolver")?;
        let guard=d.link_initializer(composite,&mut vec![])?;
        d.vm.invoke(guard.method,&[])?;
        let crate::UsageIdentity::Class{type_def:defaults}=crate::RuntimeMetadata::describe(&d.types,0x34f2c50)? else {anyhow::bail!("invalid default settings")};
        let get=|owner|->Result<i32>{d.objects.static_reference(owner,d.types.class_layout(owner)?.static_field_at(0)?.token)?.context("missing singleton")};
        let options=get(defaults)?;
        let resolver=get(composite)?;
        let owner=meta.named_type("MessagePack","MessagePack","MessagePackSerializerOptions")?;
        let va=d.types.pe.image_base()+0x132c3b0;
        let (method,returned)=MethodResolver{domain:&mut d,callers:&mut vec![]}.instance_method(va,owner,&[native_image::InstanceArgument::Class(composite)],false)?.context("missing WithResolver")?;
        assert_eq!(returned,Some(owner));
        let using=|d:&mut Domain,id|->Result<i32>{Ok(d.vm.invoke(method.clone(),&[Value::I32(id),Value::I32(resolver)])?.context("missing options")?.as_i32()?)};
        let copy=using(&mut d,options)?;
        assert_ne!(copy,options);
        assert_eq!(using(&mut d,copy)?,copy);
        let rt=d.vm.shared_runtime();
        rt.lock()?.collect_garbage()?;
        let before=d.objects.inspect(&rt.lock()?,options)?;
        let after=d.objects.inspect(&rt.lock()?,copy)?;
        assert_eq!(before.fields.len(),after.fields.len());
        for (old,new) in before.fields.iter().zip(&after.fields){
            assert_eq!(old.offset,new.offset);
            if old.offset==16 {assert_ne!(old.value,new.value)} else {assert_eq!(old.value,new.value)}
        }
        Ok(())
    }
    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT; executes the original RuntimeType initializer"]
    fn installed_runtime_type_initializes_canonical_reflection_objects() -> Result<()> {
        let root=std::path::PathBuf::from(std::env::var("ROOM_GIRL_ROOT")?);
        let bytes=std::fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        let image=std::fs::read(root.join("GameAssembly.dll"))?;
        let meta=Metadata::parse(&bytes)?;
        let mut d=Domain::new(&meta,&image)?;
        let owner=meta.named_type("mscorlib","System","RuntimeType")?;
        let init=d.link_initializer(owner,&mut vec![])?;
        d.vm.invoke(init.method.clone(),&[])?;
        let get_type=d.objects.object_get_type(&mut d.vm,&d.types,init.method,None)?;
        let layout=d.types.class_layout(owner)?;
        let shared=d.vm.shared_runtime();
        shared.lock()?.collect_garbage()?;
        let mut unique=std::collections::HashSet::new();
        for (off,name) in [(0,"ValueType"),(8,"Enum"),(16,"Object"),(24,"String"),(32,"Delegate"),(48,"TypedReference")] {
            let token=layout.static_field_at(off)?.token;
            let id=d.objects.static_reference(owner,token)?.context("missing reflected type")?;
            assert!(unique.insert(id));
            let snap=d.objects.inspect(&shared.lock()?,id)?;
            let FieldValue::Scalar(bytes)=&snap.fields.iter().find(|f|f.offset==16).context("missing _impl")?.value else {anyhow::bail!("invalid RuntimeType payload")};
            let handle=u64::from_le_bytes(bytes.as_slice().try_into()?);
            let (_,index)=meta.by_value_type_index("mscorlib","System",name)?;
            assert_eq!(d.vm.metadata.lookup(handle)?.identity,crate::UsageIdentity::Type{type_index:index});
            let a=d.vm.invoke(get_type.clone(),&[Value::I32(id)])?;
            let b=d.vm.invoke(get_type.clone(),&[Value::I32(id)])?;
            assert!(a.is_some()); assert_eq!(a,b);
        }
        Ok(())
    }
    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT; executes the original System.Type initializer"]
    fn installed_type_initializer_binds_three_distinct_member_filters() -> Result<()> {
        let root=std::path::PathBuf::from(std::env::var("ROOM_GIRL_ROOT")?);
        let bytes=std::fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        let image=std::fs::read(root.join("GameAssembly.dll"))?;
        let meta=Metadata::parse(&bytes)?;
        let mut d=Domain::new(&meta,&image)?;
        d.invoke_static("mscorlib","System","Type",".cctor",&[])?;
        let base=meta.named_type("mscorlib","System","Type")?;
        let layout=d.types.class_layout(base)?;
        let shared=d.vm.shared_runtime();
        shared.lock()?.collect_garbage()?;
        let mut targets=std::collections::HashSet::new();
        for offset in [0,8,16] {
            let token=layout.static_field_at(offset)?.token;
            let handle=d.objects.static_reference(base,token)?.context("unpublished member filter")?;
            let fields=d.objects.inspect(&shared.lock()?,handle)?.fields;
            let method=fields.iter().find(|f| f.offset==16).context("delegate method pointer")?;
            let FieldValue::Scalar(bytes)=&method.value else {anyhow::bail!("missing filter method")};
            assert!(targets.insert(bytes.clone()));
        }
        for offset in [24,40] {
            assert!(d.objects.static_reference(base,layout.static_field_at(offset)?.token)?.is_some());
        }
        Ok(())
    }
    #[test]
    #[ignore = "requires installed ROOM_GIRL_ROOT; executes SequencePool..cctor"]
    fn installed_sequence_pool_has_processor_limit_and_typed_pools() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var("ROOM_GIRL_ROOT")?);
        let bytes =
            std::fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        let image = std::fs::read(root.join("GameAssembly.dll"))?;
        let meta = Metadata::parse(&bytes)?;
        let mut d = Domain::new(&meta, &image)?;
        d.invoke_static("MessagePack", "MessagePack", "SequencePool", ".cctor", &[])?;
        let owner = meta.named_type("MessagePack", "MessagePack", "SequencePool")?;
        let token = d.types.class_layout(owner)?.static_field_at(0)?.token;
        let id = d
            .objects
            .static_reference(owner, token)?
            .context("unpublished shared pool")?;
        let shared = d.vm.shared_runtime();
        shared.lock()?.collect_garbage()?;
        let snap = d.objects.inspect(&shared.lock()?, id)?;
        let field = |off| &snap.fields.iter().find(|f| f.offset == off).unwrap().value;
        assert_eq!(
            field(16),
            &FieldValue::Scalar(
                (2 * crate::clr::Runtime::processor_count()?)
                    .to_le_bytes()
                    .to_vec()
            )
        );
        assert!(matches!(field(24), FieldValue::Reference(Some(_))));
        assert!(matches!(field(32), FieldValue::Reference(Some(_))));
        assert_ne!(field(24), field(32));
        Ok(())
    }

    #[test]
    #[ignore = "requires installed ROOM_GIRL_ROOT; native security initialization and cache"]
    fn installed_security_constructs_reference_buckets_and_lock() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var("ROOM_GIRL_ROOT")?);
        let bytes =
            std::fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        let image = std::fs::read(root.join("GameAssembly.dll"))?;
        let meta = Metadata::parse(&bytes)?;
        let mut d = Domain::new(&meta, &image)?;
        d.invoke_static_token("MessagePack.dll", 0x060000c9, &[])?;
        let table = meta.named_type(
            "MessagePack",
            "MessagePack.Internal",
            "ThreadsafeTypeKeyHashTable`1",
        )?;
        let instances = d.objects.instances(table)?;
        assert!(!instances.is_empty());
        let shared = d.vm.shared_runtime();
        let mut rt = shared.lock()?;
        rt.collect_garbage()?;
        for id in instances {
            let snap = d.objects.inspect(&rt, id)?;
            let field = |off| &snap.fields.iter().find(|f| f.offset == off).unwrap().value;
            let FieldValue::Reference(Some(vector)) = field(16) else {
                anyhow::bail!("missing buckets")
            };
            let crate::clr::value::ObjectData::Array { elements, .. } = rt.heap.get(*vector)?
            else {
                anyhow::bail!("expected bucket array")
            };
            assert_eq!(elements.len(), 8);
            assert!(
                elements
                    .iter()
                    .all(|v| matches!(v, crate::clr::Value::Null))
            );
            assert_eq!(field(24), &FieldValue::Scalar(vec![0; 4]));
            assert!(matches!(field(32), FieldValue::Reference(Some(_))));
            assert_eq!(
                field(40),
                &FieldValue::Scalar(0.75f32.to_le_bytes().to_vec())
            );
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires installed ROOM_GIRL_ROOT; executes the original lazy factory publication"]
    fn installed_fallback_comparer_binds_its_lazy_reflection_factory() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var("ROOM_GIRL_ROOT")?);
        let bytes =
            std::fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        let image = std::fs::read(root.join("GameAssembly.dll"))?;
        let meta = Metadata::parse(&bytes)?;
        let mut d = Domain::new(&meta, &image)?;
        d.invoke_static_token("MessagePack.dll", 0x060000d4, &[])?;
        let owner = meta.runtime_method(42179)?.owner;
        let closure = d.objects.instances(owner)?;
        assert_eq!(closure.len(), 1);
        let lazy = meta.named_type("mscorlib", "System", "Lazy`1")?;
        let instances = d.objects.instances(lazy)?;
        assert_eq!(instances.len(), 1);
        let shared = d.vm.shared_runtime();
        shared.lock()?.collect_garbage()?;
        let snap = d.objects.inspect(&shared.lock()?, instances[0])?;
        let field = |off| &snap.fields.iter().find(|f| f.offset == off).unwrap().value;
        assert_eq!(field(16), &FieldValue::Reference(None));
        assert!(matches!(field(24), FieldValue::Reference(Some(_))));
        assert!(matches!(field(32), FieldValue::Reference(Some(_))));
        assert_ne!(field(24), field(32));
        let func = meta.named_type("mscorlib", "System", "Func`1")?;
        assert_eq!(d.objects.instances(func)?.len(), 2);
        Ok(())
    }

    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT; original security constructor prefix and nullable field"]
    fn installed_constructor_writes_its_own_receiver() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var("ROOM_GIRL_ROOT")?);
        let image = std::fs::read(root.join("GameAssembly.dll"))?;
        let bytes =
            std::fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        let meta = Metadata::parse(&bytes)?;
        let mut d = Domain::new(&meta, &image)?;
        let owner = meta.named_type("MessagePack", "MessagePack", "MessagePackSecurity")?;
        let noop = d.vm.shared_runtime().lock()?.define_scalar_callback(
            0,
            false,
            std::sync::Arc::new(|_, _| Ok(None)),
        )?;
        let allocate = d
            .objects
            .allocator(&mut d.vm, &d.types, owner, noop.clone())?;
        let one = d.vm.invoke(allocate.clone(), &[])?.unwrap();
        let two = d.vm.invoke(allocate, &[])?.unwrap();
        let rva = 0x132b9f0;
        let mut body = crate::burst_delegate::executable(&d.types.pe, rva, 0x3a)?.to_vec();
        // Stop after the original depth store and System.Object constructor.
        body.extend([
            0x48, 0x8b, 0x5c, 0x24, 0x30, 0x48, 0x83, 0xc4, 0x20, 0x5f, 0xc3,
        ]);
        let sig = StaticSignature {
            parameters: vec![Primitive::I32],
            result: Primitive::Void,
        };
        let lifted = native_image::lift_typed(
            d.types.arch,
            &body,
            d.types.pe.image_base(),
            rva,
            &sig,
            &mut MethodResolver {
                domain: &mut d,
                callers: &mut Vec::new(),
            },
            &[native_image::InstanceArgument::Class(owner)],
            None,
        )?;
        let m =
            d.vm.install(&sig, lifted, |r, w| module_byte(&d.types.pe, r, w))?;
        d.vm.invoke(m.clone(), std::slice::from_ref(&one))?;
        let shared = d.vm.shared_runtime();
        for (id, expected) in [(one, i32::MAX), (two, 0)] {
            let snap = d.objects.inspect(&shared.lock()?, id.as_i32()?)?;
            assert_eq!(
                snap.fields
                    .iter()
                    .find(|f| f.offset == 28)
                    .map(|f| &f.value),
                Some(&FieldValue::Scalar(expected.to_le_bytes().to_vec()))
            );
        }
        assert!(
            d.vm.invoke(m, &[Value::I32(0)])
                .unwrap_err()
                .to_string()
                .contains("NullReferenceException")
        );
        let options =
            meta.named_type("MessagePack", "MessagePack", "MessagePackSerializerOptions")?;
        let ctor = d.objects.allocator(&mut d.vm, &d.types, options, noop)?;
        let options_id = d.vm.invoke(ctor, &[])?.unwrap().as_i32()?;
        let layout = d.types.class_layout(options)?;
        let field = layout
            .fields
            .iter()
            .find(|f| f.name == "<OldSpec>k__BackingField")
            .unwrap();
        let snap = d.objects.inspect(&shared.lock()?, options_id)?;
        assert_eq!(
            snap.fields
                .iter()
                .find(|f| f.token == field.token)
                .map(|f| &f.value),
            Some(&FieldValue::Scalar(vec![0; 2]))
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires installed ROOM_GIRL_ROOT; complete original MessagePack initializer"]
    fn installed_messagepack_publishes_both_set_elements() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var("ROOM_GIRL_ROOT")?);
        let image = std::fs::read(root.join("GameAssembly.dll"))?;
        let bytes =
            std::fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        let metadata = Metadata::parse(&bytes)?;
        let mut d = Domain::new(&metadata, &image)?;
        d.invoke_static(
            "MessagePack.dll",
            "MessagePack",
            "MessagePackSerializerOptions",
            ".cctor",
            &[],
        )?;
        let owner =
            metadata.named_type("MessagePack", "MessagePack", "MessagePackSerializerOptions")?;
        let layout = d.types.class_layout(owner)?;
        let id = d
            .objects
            .static_reference(owner, layout.static_field_at(8)?.token)?
            .context("missing published set")?;
        let shared = d.vm.shared_runtime();
        shared.lock()?.collect_garbage()?;
        let snap = d.objects.inspect(&shared.lock()?, id)?;
        let field = |offset| {
            &snap
                .fields
                .iter()
                .find(|f| f.offset == offset)
                .unwrap()
                .value
        };
        assert_eq!(field(32), &FieldValue::Scalar(2i32.to_le_bytes().to_vec()));
        assert_eq!(
            field(40),
            &FieldValue::Scalar((-1i32).to_le_bytes().to_vec())
        );
        assert!(matches!(field(48), FieldValue::Reference(Some(_))));
        let base = d.types.pe.image_base();
        let add = d
            .objects
            .link_set(
                &mut d.vm,
                &d.types,
                base + 0xe329e0,
                0x34f7c10,
                0x34e2168,
                true,
            )?
            .unwrap();
        for (slot, index) in [(0x3497a50, 7315), (0x34980d0, 7323)] {
            let (literal, _) = d.objects.literal(&mut d.vm, &d.types, slot, index, false)?;
            let item = d.vm.invoke(literal, &[])?.unwrap();
            assert_eq!(
                d.vm.invoke(add.clone(), &[Value::I32(id), item])?,
                Some(Value::I32(0))
            );
        }
        for result in [1, 0] {
            assert_eq!(
                d.vm.invoke(add.clone(), &[Value::I32(id), Value::I32(0)])?,
                Some(Value::I32(result))
            );
        }
        assert!(
            d.objects
                .link_set(
                    &mut d.vm,
                    &d.types,
                    base + 0xe329e1,
                    0x34f7c10,
                    0x34e2168,
                    true
                )
                .is_err()
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT; original MessagePack Regex instance call and publication"]
    fn installed_messagepack_constructs_working_regex() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var("ROOM_GIRL_ROOT")?);
        let image = std::fs::read(root.join("GameAssembly.dll"))?;
        let bytes =
            std::fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        let meta = Metadata::parse(&bytes)?;
        let mut domain = Domain::new(&meta, &image)?;
        let image_name = "MessagePack.dll";
        let token = meta.static_method_token(
            image_name,
            "MessagePack",
            "MessagePackSerializerOptions",
            ".cctor",
        )?;
        let table = il2cpp_code::module_table(&domain.types.pe, domain.types.arch, image_name)?;
        let (rva, body) = il2cpp_code::method_body(&domain.types.pe, table, image_name, token)?;
        // Stop the fixture after the original write barrier publishes the Regex.
        assert_eq!(rva, 0x132c4c0);
        assert_eq!(body[0xaf], 0xe8);
        let mut prefix = body[..0xb4].to_vec();
        prefix.extend([0x48, 0x83, 0xc4, 0x20, 0x5b, 0xc3]);
        let sig = domain.types.static_signature(image_name, token)?;
        let code = native_image::lift_with_classes(
            domain.types.arch,
            &prefix,
            domain.types.pe.image_base(),
            rva,
            &sig,
            &mut MethodResolver {
                domain: &mut domain,
                callers: &mut Vec::new(),
            },
        )?;
        let method = domain.vm.install(&sig, code, |rva, write| {
            module_byte(&domain.types.pe, rva, write)
        })?;
        domain.vm.invoke(method, &[])?;
        let (options, _) =
            meta.by_value_type_index(image_name, "MessagePack", "MessagePackSerializerOptions")?;
        let layout = domain.types.class_layout(options)?;
        let stat = layout.static_field_at(0)?;
        let id = domain
            .objects
            .static_reference(options, stat.token)?
            .context("Regex was not published")?;
        let shared = domain.vm.shared_runtime();
        let mut rt = shared.lock()?;
        let snapshot = domain.objects.inspect(&rt, id)?;
        assert_eq!(snapshot.type_def, 2676);
        let scalar = |offset| {
            snapshot
                .fields
                .iter()
                .find(|field| field.offset == offset)
                .map(|field| &field.value)
        };
        assert_eq!(
            scalar(32),
            Some(&FieldValue::Scalar(8i32.to_le_bytes().to_vec()))
        );
        assert_eq!(
            scalar(40),
            Some(&FieldValue::Scalar((-10000i64).to_le_bytes().to_vec()))
        );
        assert_eq!(
            scalar(72),
            Some(&FieldValue::Scalar(1i32.to_le_bytes().to_vec()))
        );
        rt.collect_garbage()?;
        assert!(domain.objects.regex_match_text(
            &mut rt,
            id,
            "Example, Version=1.2.3.4, Culture=neutral, PublicKeyToken=null"
        )?);
        assert!(
            !domain
                .objects
                .regex_match_text(&mut rt, id, "Example, Version=1.2.3.4")?
        );
        drop(rt);
        // Link the registered instance overload and pass a real guest string ticket.
        let system = il2cpp_code::module_table(&domain.types.pe, domain.types.arch, "System.dll")?;
        let (entry, _) =
            il2cpp_code::method_body(&domain.types.pe, system, "System.dll", 0x060002c3)?;
        let va = domain.types.pe.image_base() + u64::from(entry);
        let (is_match, returns_bool) = MethodResolver {
            domain: &mut domain,
            callers: &mut Vec::new(),
        }
        .regex_instance(va, 2676)?
        .context("missing Regex.IsMatch(string)")?;
        assert!(returns_bool);
        let (literal, _) =
            domain
                .objects
                .literal(&mut domain.vm, &domain.types, 0x3497a50, 7315, true)?;
        let input = domain
            .vm
            .invoke(literal, &[])?
            .context("missing string ticket")?;
        assert_eq!(
            domain
                .vm
                .invoke(is_match.clone(), &[Value::I32(id), input])?,
            Some(Value::I32(0))
        );
        let error = domain
            .vm
            .invoke(is_match.clone(), &[Value::I32(0), Value::I32(0)])
            .unwrap_err();
        assert!(
            error.to_string().contains("NullReferenceException"),
            "{error}"
        );
        let error = domain
            .vm
            .invoke(is_match, &[Value::I32(id), Value::I32(0)])
            .unwrap_err();
        assert!(
            error.to_string().contains("ArgumentNullException"),
            "{error}"
        );

        Ok(())
    }

    #[test]
    #[ignore = "requires installed ROOM_GIRL_ROOT; actual Regex allocation and initializer"]
    fn installed_inline_regex_allocation_uses_original_slot_and_class_guard() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var("ROOM_GIRL_ROOT")?);
        let image = std::fs::read(root.join("GameAssembly.dll"))?;
        let data =
            std::fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        let meta = Metadata::parse(&data)?;
        let mut d = Domain::new(&meta, &image)?;
        let method = meta.static_method_token(
            "MessagePack",
            "MessagePack",
            "MessagePackSerializerOptions",
            ".cctor",
        )?;
        let module = il2cpp_code::module_table(&d.types.pe, d.types.arch, "MessagePack.dll")?;
        let (rva, body) = il2cpp_code::method_body(&d.types.pe, module, "MessagePack.dll", method)?;
        // Original MethodDef +0x76 loads Regex TypeInfo; +0x7d calls object_new.
        let mut site = crate::burst_delegate::Reader {
            base: rva,
            bytes: body,
            pc: 0x76,
        };
        let slot = site.slot(0x0d)?;
        let va = d.types.pe.image_base() + u64::from(site.call()?);
        let (factory, _) = MethodResolver {
            domain: &mut d,
            callers: &mut Vec::new(),
        }
        .allocator(va, slot)?
        .context("missing original allocator")?;
        let obj = d.vm.invoke(factory, &[])?.unwrap().as_i32()?;
        assert_eq!(d.objects.instances(2676)?, [obj]);
        let shared = d.vm.shared_runtime();
        let snapshot = d.objects.inspect(&shared.lock()?, obj)?;
        assert_eq!(snapshot.fields.len(), 12);
        for (token, offset, width) in [(0x04000236, 32, 4), (0x04000239, 40, 8)] {
            let f = snapshot
                .fields
                .iter()
                .find(|f| f.token == token)
                .context("missing inline field")?;
            assert_eq!(
                (f.offset, &f.value),
                (offset, &FieldValue::Scalar(vec![0; width]))
            );
        }
        assert_eq!(
            snapshot
                .fields
                .iter()
                .filter(|f| f.value == FieldValue::Reference(None))
                .count(),
            8
        );
        assert!(d.objects.static_reference(2676, 0x04000245)?.is_some());
        assert_eq!(d.statics.scalar_value(&d.vm, 2676, 0x04000246)?, Some(15));
        Ok(())
    }
}
