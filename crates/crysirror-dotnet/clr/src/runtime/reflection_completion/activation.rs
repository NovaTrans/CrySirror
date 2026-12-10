//! Type-based activation shares reflection conversion, defaults, constructor
//! initialization and exception transport. Selection never executes a ctor.
use super::*;

const INSTANCE:u32=4;
const PUBLIC:u32=16;
const NONPUBLIC:u32=32;
const CREATE:u32=0x200;
const OPTIONAL:u32=0x40000;

#[derive(Clone)]
struct Candidate { method:MethodHandle, parameters:Vec<TypeHandle>, expanded:Option<TypeHandle> }

fn missing()->Trap { managed("System.MissingMethodException","A matching constructor was not found.").into() }

impl Runtime {
    fn activation_work(&mut self,count:usize)->Result<()> {
        self.steps=self.steps.checked_add(count as u64).ok_or_else(||Error::ResourceLimit("activation work overflow".into()))?;
        if self.config.max_steps.is_some_and(|max|self.steps>max){return Err(Error::ResourceLimit("activation execution budget".into()));}
        Ok(())
    }
    fn activation_definitions(&mut self,owner:&TypeHandle)->Result<Vec<MethodHandle>> {
        if owner.is_builtin() {
            return self.bcl_reflection_members(owner)
                .or_else(||self.initialization_reflection_members(owner))
                .or_else(||self.intrinsic_collection_members(owner)).unwrap_or_else(||Ok(Vec::new()));
        }
        Ok(self.assembly(owner.assembly)?.type_def(owner.token)?.methods.iter().map(|token|MethodHandle{
            assembly:owner.assembly,token:*token,type_args:(owner.generic_args.clone()).into(),method_args:(vec![]).into(),
        }).collect())
    }
    fn activation_parameter_optional(&self,method:&MethodHandle,index:usize)->Result<bool> {
        if method.assembly==usize::MAX {
            return Ok(self.intrinsic_parameter_metadata(method,index as u16+1).is_some_and(|(_,_,flags)|flags&16!=0));
        }
        Ok(self.assembly(method.assembly)?.params.iter().any(|p|p.method==method.token&&p.sequence as usize==index+1&&p.flags&16!=0))
    }
    fn activation_params(&mut self,method:&MethodHandle,count:usize)->Result<bool> {
        if method.assembly==usize::MAX || count==0{return Ok(false);}
        let token=self.assembly(method.assembly)?.params.iter()
            .find(|p|p.method==method.token&&p.sequence as usize==count).map(|p|p.token);
        match token { Some(token)=>self.reflection_parameter_has_attribute(method.assembly,token,"System.ParamArrayAttribute"),None=>Ok(false) }
    }
    fn activation_argument_matches(&mut self,value:&Value,target:&TypeHandle,exact:bool,optional:bool)->Result<bool> {
        if self.reflection_is_sentinel(value,MISSING)?{return Ok(optional);}
        if matches!(value,Value::Null){return Ok(true);}
        let actual=self.value_type(value)?;
        let (target,byref)=match self.compound_elements.get(target){Some((element,CompoundTypeKind::ByRef))=>(element.clone(),true),_=>(target.clone(),false)};
        if actual==target{return Ok(true);}
        if exact || byref{return Ok(false);}
        if self.type_assignable(&actual,&target)?{return Ok(true);}
        self.reflection_bind_primitive_type(&actual,&target)
    }
    fn activation_candidate(&mut self,method:MethodHandle,values:&[Value],flags:u32,simple:bool,custom:bool)->Result<Option<Candidate>> {
        self.activation_work(1+values.len())?;
        let definition=self.reflection_method_definition(&method)?;
        if definition.name!=".ctor" || !definition.signature.has_this || flags&INSTANCE==0
            || flags & if definition.flags&7==6{PUBLIC}else{NONPUBLIC} ==0 {return Ok(None);}
        let parameters=definition.signature.params.iter().map(|s|self.resolve_sig(method.assembly,s,&method.type_args,&[])).collect::<Result<Vec<_>>>()?;
        if simple && !parameters.is_empty(){return Ok(None);}
        let requested=values.iter().map(|v|if matches!(v,Value::Null){Ok(TypeHandle::builtin(28))}else{self.value_type(v)}).collect::<Result<Vec<_>>>()?;
        if !self.reflection_constructor_candidate(method.assembly,&definition,&parameters,&requested,flags)?{return Ok(None);}
        if custom{return Ok(Some(Candidate{method,parameters,expanded:None}));}
        let params=self.activation_params(&method,parameters.len())?;
        let mut expanded=None;
        if params && (values.len()!=parameters.len() || values.last().is_some_and(|v|matches!(v,Value::Null))
            || match values.last(){Some(v)=>!self.activation_argument_matches(v,parameters.last().unwrap(),false,false)?,None=>true}) {
            expanded=match self.compound_elements.get(parameters.last().unwrap()){Some((element,CompoundTypeKind::Vector))=>Some(element.clone()),_=>return Ok(None)};
        }
        let fixed=parameters.len()-usize::from(expanded.is_some());
        if values.len()>parameters.len() && expanded.is_none(){return Ok(None);}
        for (index,target) in parameters.iter().take(fixed).enumerate(){
            match values.get(index){
                Some(value)=>if !self.activation_argument_matches(value,target,flags&EXACT_BINDING as u32!=0,flags&OPTIONAL!=0)?{return Ok(None);},
                None=>if flags&OPTIONAL==0 || !self.activation_parameter_optional(&method,index)?{return Ok(None);},
            }
        }
        if let Some(element)=&expanded {
            for value in values.iter().skip(fixed){
                if matches!(value,Value::Null) && self.is_value_type(element)?{return Ok(None);}
                if !self.activation_argument_matches(value,element,flags&EXACT_BINDING as u32!=0,false)?{return Ok(None);}
            }
        }
        Ok(Some(Candidate{method,parameters,expanded}))
    }
    fn activation_compare(&mut self,left:&Candidate,right:&Candidate,values:&[Value])->Result<i32> {
        if left.expanded.is_none()!=right.expanded.is_none(){return Ok(if left.expanded.is_none(){1}else{2});}
        let mut left_better=false;let mut right_better=false;
        for (index,value) in values.iter().enumerate(){
            if self.reflection_is_sentinel(value,MISSING)?{continue;}
            let parameter=|candidate:&Candidate|candidate.expanded.as_ref().filter(|_|index>=candidate.parameters.len()-1)
                .or_else(||candidate.parameters.get(index)).cloned();
            let (Some(l),Some(r))=(parameter(left),parameter(right))else{continue;};
            if l==r{continue;}
            let order=if matches!(value,Value::Null){
                let lr=self.reflection_constructor_accepts(&[l.clone()],&[r.clone()],false)?;
                let rl=self.reflection_constructor_accepts(&[r.clone()],&[l.clone()],false)?;
                if lr==rl{0}else if lr{2}else{1}
            }else{
                let actual=self.value_type(value)?;
                self.reflection_constructor_more_specific(&[l],&[r],&[actual])?
            };
            if order==0{return Ok(0);}
            left_better|=order==1;right_better|=order==2;
        }
        Ok(if left_better==right_better{0}else if left_better{1}else{2})
    }
    fn activation_select(&mut self,candidates:Vec<Candidate>,values:&[Value])->VmResult<Candidate> {
        if candidates.is_empty(){return Err(missing());}
        let mut best=0;let mut ambiguous=false;
        for index in 1..candidates.len(){
            match self.activation_compare(&candidates[best],&candidates[index],values)?{
                2=>{best=index;ambiguous=false;},0=>ambiguous=true,_=>{}
            }
        }
        // Recheck the winner against all alternatives; a later candidate may
        // resolve an earlier ambiguity, but must dominate every alternative.
        for (index,candidate) in candidates.iter().enumerate(){
            if index!=best && self.activation_compare(&candidates[best],candidate,values)?!=1{ambiguous=true;}
        }
        if ambiguous{return Err(managed("System.Reflection.AmbiguousMatchException","Multiple constructors match the arguments.").into());}
        Ok(candidates[best].clone())
    }
    fn activation_default_builtin(&mut self,ty:&TypeHandle,generic:bool)->VmResult<Value> {
        if self.is_value_type(ty)? {
            let value=self.default_value(ty)?;
            return if generic{Ok(value)}else{self.box_for_type(value,ty).map_err(Into::into)};
        }
        if !self.generic_argument_has_default_constructor(ty)?{return Err(missing());}
        let object=Value::Object(self.new_object(ty)?);self.transient_roots.push(object.clone());
        let call=ExternalMethod{owner:ty.clone(),assembly:usize::MAX,name:".ctor".into(),method_token:None,method_args:vec![],
            signature:MethodSig{has_this:true,explicit_this:false,generic_arity:0,calling_convention:0,sentinel:None,params:vec![],return_type:TypeSig::Void}};
        self.call_external(&call,&[object.clone()])?;
        Ok(object)
    }
    fn activation_custom(&mut self,candidates:Vec<Candidate>,values:&[Value],original:&Value,flags:u32,binder:&Value,culture:&Value)->VmResult<Value>{
        if candidates.is_empty(){return Err(missing());}
        let method_base=self.builtin_type("System.Reflection.MethodBase");
        let method_array=self.compound_type(method_base.clone(),CompoundTypeKind::Vector)?;
        let object=TypeHandle::builtin(28);
        let object_array=self.compound_type(object.clone(),CompoundTypeKind::Vector)?;
        let args_byref=self.compound_type(object_array.clone(),CompoundTypeKind::ByRef)?;
        let object_byref=self.compound_type(object.clone(),CompoundTypeKind::ByRef)?;
        let modifier=self.builtin_type("System.Reflection.ParameterModifier");
        let modifiers=self.compound_type(modifier,CompoundTypeKind::Vector)?;
        let strings=self.compound_type(TypeHandle::builtin(14),CompoundTypeKind::Vector)?;
        let flag_type=self.builtin_type("System.Reflection.BindingFlags");
        let culture_type=self.builtin_type("System.Globalization.CultureInfo");
        let mut methods=Vec::new();
        for candidate in &candidates{
            let definition=self.reflection_method_definition(&candidate.method)?;
            let owner=self.reflection_method_owner(&candidate.method,&definition);
            let value=self.ca_member_object("System.Reflection.ConstructorInfo",&owner,candidate.method.token)?;
            self.transient_roots.push(value.clone());methods.push(value);
        }
        let methods=Value::Object(self.make_array(method_base.clone(),methods)?);self.transient_roots.push(methods.clone());
        let input=if matches!(original,Value::Null){Value::Object(self.make_array(object.clone(),values.to_vec())?)}else{original.clone()};
        self.transient_roots.push(input.clone());
        let args_storage=self.make_array(object_array,vec![input])?;self.transient_roots.push(Value::Object(args_storage));
        let state_storage=self.make_array(object.clone(),vec![Value::Null])?;self.transient_roots.push(Value::Object(state_storage));
        let args_reference=Value::ByRef(ManagedByRef::ArrayElement{array:args_storage,index:0});
        let state_reference=Value::ByRef(ManagedByRef::ArrayElement{array:state_storage,index:0});
        let chosen=self.reflection_private_callback(binder.clone(),"System.Reflection.Binder","BindToMethod",
            vec![flag_type,method_array,args_byref.clone(),modifiers,culture_type,strings,object_byref],method_base,
            &[Value::I32(flags as i32),methods,args_reference.clone(),Value::Null,culture.clone(),Value::Null,state_reference])?;
        if matches!(chosen,Value::Null){return Err(missing());}
        self.transient_roots.push(chosen.clone());
        let method=self.reflection_member_method(&chosen)?;
        if !candidates.iter().any(|candidate|candidate.method==method){
            return Err(argument("Activator Binder selected a constructor outside its candidate set").into());
        }
        let parameter_array=self.array_elements(&Value::Object(args_storage))?.remove(0);
        self.transient_roots.push(parameter_array.clone());
        let parameters=if matches!(parameter_array,Value::Null){Vec::new()}else{self.array_elements(&parameter_array)?};
        let result=self.reflection_construct_with_options(&method,&parameters,parameter_array.object_ref(),flags as i32,binder,culture)?;
        self.transient_roots.push(result.clone());
        let state=self.array_elements(&Value::Object(state_storage))?.remove(0);
        if !matches!(state,Value::Null){
            self.transient_roots.push(state.clone());
            self.reflection_private_callback(binder.clone(),"System.Reflection.Binder","ReorderArgumentArray",
                vec![args_byref,object],TypeHandle::builtin(1),&[args_reference,state])?;
        }
        Ok(result)
    }
    pub(crate) fn activator_call(&mut self,e:&ExternalMethod,args:&[Value])->VmResult<Option<Value>> {
        if !e.owner.is_builtin() || !e.owner.generic_args.is_empty() || self.base_type_name(&e.owner)?!="System.Activator" || e.name!="CreateInstance"{return Err(unsupported(e));}
        let object=TypeHandle::builtin(28);let ty_type=self.builtin_type("System.Type");
        let array=self.compound_type(object.clone(),CompoundTypeKind::Vector)?;
        let bool_type=TypeHandle::builtin(2);let flags_type=self.builtin_type("System.Reflection.BindingFlags");
        let binder_type=self.builtin_type("System.Reflection.Binder");let culture_type=self.builtin_type("System.Globalization.CultureInfo");
        let generic=e.method_args.len()==1&&e.signature.return_type==TypeSig::MVar(0)
            &&self.async_signature_shape(e,args,false,1,&[],&e.method_args[0].clone());
        let (ty,values_value,mut flags,binder,culture,attributes,simple)=if generic {
            (e.method_args[0].clone(),Value::Null,INSTANCE|PUBLIC,Value::Null,Value::Null,Value::Null,true)
        } else {
            let shapes:Vec<Vec<TypeHandle>>=vec![vec![ty_type.clone()],vec![ty_type.clone(),bool_type],vec![ty_type.clone(),array.clone()],
                vec![ty_type.clone(),array.clone(),array.clone()],vec![ty_type.clone(),flags_type.clone(),binder_type.clone(),array.clone(),culture_type.clone()],
                vec![ty_type.clone(),flags_type,binder_type,array.clone(),culture_type,array.clone()]];
            let Some(shape)=shapes.iter().position(|p|self.async_signature_shape(e,args,false,0,p,&object))else{return Err(unsupported(e));};
            if matches!(args[0],Value::Null){return Err(self.reflection_instantiation_error("System.ArgumentNullException","type is null",Some("type")));}
            let ty=self.reflected_type(&args[0])?;
            match shape {
                0=>(ty,Value::Null,INSTANCE|PUBLIC,Value::Null,Value::Null,Value::Null,true),
                1=>(ty,Value::Null,INSTANCE|PUBLIC|if args[1].as_i32()?!=0{NONPUBLIC}else{0},Value::Null,Value::Null,Value::Null,true),
                2=>(ty,args[1].clone(),INSTANCE|PUBLIC|CREATE,Value::Null,Value::Null,Value::Null,false),
                3=>(ty,args[1].clone(),INSTANCE|PUBLIC|CREATE,Value::Null,Value::Null,args[2].clone(),false),
                _=>(ty,args[3].clone(),args[1].as_i32()? as u32,args[2].clone(),args[4].clone(),args.get(5).cloned().unwrap_or(Value::Null),false),
            }
        };
        let mark=self.transient_roots.len();self.transient_roots.extend_from_slice(args);
        let result=(||{
            if !matches!(attributes,Value::Null)&&!self.array_elements(&attributes)?.is_empty(){return Err(managed("System.PlatformNotSupportedException","Activation attributes are not supported.").into());}
            if self.reflection_contains_generic_parameters(&ty)?{return Err(self.reflection_instantiation_error("System.ArgumentException","cannot create an open generic type",None));}
            self.validate_constructed_type(&ty)?;
            if self.compound_elements.contains_key(&ty){return Err(missing());}
            if ty==TypeHandle::builtin(1)||self.generic_type_is_byref_like(&ty)?{return Err(managed("System.NotSupportedException","This type cannot be activated.").into());}
            if self.generic_type_is_abstract(&ty)?{return Err(missing());}
            if flags&0xff==0{flags|=PUBLIC|INSTANCE|CREATE;}
            if !matches!(values_value,Value::Null)&&!self.assignable(&values_value,&array)?{
                return Err(argument("Activator arguments must be an object array").into());
            }
            let values=if matches!(values_value,Value::Null){Vec::new()}else{self.array_elements(&values_value)?};
            self.transient_roots.extend_from_slice(&values);
            let custom=!matches!(binder,Value::Null)&&!self.reflection_is_sentinel(&binder,"System.DefaultBinder")?;
            let definitions=self.activation_definitions(&ty)?;
            let mut candidates=Vec::new();
            for method in &definitions{
                if let Some(candidate)=self.activation_candidate(method.clone(),&values,flags,simple,custom)?{candidates.push(candidate);}
            }
            if candidates.is_empty() && values.is_empty() && flags&INSTANCE!=0 && flags&PUBLIC!=0 {
                let value_type=self.is_value_type(&ty)?;
                if value_type && !definitions.iter().any(|m|self.reflection_method_definition(m).is_ok_and(|d|d.name==".ctor"&&d.signature.params.is_empty())) {
                    return self.activation_default_builtin(&ty,generic).map(Some);
                }
                if ty.is_builtin()&&definitions.is_empty(){return self.activation_default_builtin(&ty,generic).map(Some);}
            }
            if custom{
                return self.activation_custom(candidates,&values,&values_value,flags,&binder,&culture).map(Some);
            }
            let selected=self.activation_select(candidates,&values)?;
            let fixed=selected.parameters.len()-usize::from(selected.expanded.is_some());
            let mut prepared=values.iter().take(fixed).cloned().collect::<Vec<_>>();
            while prepared.len()<fixed {prepared.push(self.reflection_sentinel(MISSING)?);}
            if let Some(element)=&selected.expanded{
                let mut elements=Vec::new();
                for value in values.iter().skip(fixed){
                    let raw=if matches!(value,Value::Null){self.default_value(element)?}else{self.unbox_for_type(value.clone(),element)?};
                    elements.push(raw);
                }
                let array=Value::Object(self.make_array(element.clone(),elements)?);self.transient_roots.push(array.clone());prepared.push(array);
            }
            let adapted=selected.expanded.is_some()||prepared.len()!=values.len();
            let parameter_array=if adapted{
                let array=self.make_array(object.clone(),prepared.clone())?;self.transient_roots.push(Value::Object(array));Some(array)
            }else{values_value.object_ref()};
            let instance=self.reflection_construct_with_options(&selected.method,&prepared,parameter_array,flags as i32,&binder,&culture)?;
            self.transient_roots.push(instance.clone());
            if adapted {
                if let (Some(original),Some(adapted))=(values_value.object_ref(),parameter_array){
                    let copied=self.array_elements(&Value::Object(adapted))?;
                    for (index,value) in copied.iter().take(fixed.min(values.len())).enumerate(){
                        self.write_byref(&ManagedByRef::ArrayElement{array:original,index},value.clone())?;
                    }
                }
            }
            Ok(Some(if generic&&self.is_value_type(&ty)?{self.unbox_for_type(instance,&ty)?}else{instance}))
        })();
        self.transient_roots.truncate(mark);result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn setup()->(Runtime,ExternalMethod,Vec<Value>){
        let mut vm=Runtime::new();
        let assembly=vm.load_assembly(include_bytes!("../../../tests/fixtures/ActivationDev35.dll")).unwrap();
        let target=vm.find_type(assembly,"Dev35Activation.IntOnly").unwrap();
        let reflected=Value::Object(vm.reflection_object(RuntimeToken::Type(target)).unwrap());
        let value=vm.box_for_type(Value::I32(19),&TypeHandle::builtin(8)).unwrap();
        let parameters=Value::Object(vm.make_array(TypeHandle::builtin(28),vec![value]).unwrap());
        let type_type=vm.builtin_type("System.Type");
        let e=ExternalMethod{owner:vm.builtin_type("System.Activator"),assembly:usize::MAX,name:"CreateInstance".into(),method_token:None,method_args:vec![],
            signature:MethodSig{has_this:false,explicit_this:false,generic_arity:0,calling_convention:0,sentinel:None,
                params:vec![TypeSig::Class(type_type.token),TypeSig::SzArray(Box::new(TypeSig::Object))],return_type:TypeSig::Object}};
        (vm,e,vec![reflected,parameters])
    }
    #[test]
    fn forged_activation_signatures_do_not_publish_or_retain_arguments(){
        let (mut vm,e,args)=setup();let before=vm.heap.stats();let roots=vm.transient_roots.len();
        let mut variants=Vec::new();
        let mut bad=e.clone();bad.owner=vm.builtin_type("System.GC");variants.push(bad);
        let mut bad=e.clone();bad.signature.return_type=TypeSig::I4;variants.push(bad);
        let mut bad=e.clone();bad.signature.explicit_this=true;variants.push(bad);
        let mut bad=e.clone();bad.signature.generic_arity=1;variants.push(bad);
        let mut bad=e.clone();bad.signature.calling_convention=5;variants.push(bad);
        for bad in variants{
            assert!(vm.activator_call(&bad,&args).is_err());
            assert_eq!(vm.heap.stats(),before);assert_eq!(vm.transient_roots.len(),roots);
        }
    }
    #[test]
    fn activation_budget_failure_preserves_arguments_and_recovers(){
        let (mut vm,e,args)=setup();let before=vm.heap.stats();let original=vm.array_elements(&args[1]).unwrap();
        let saved=vm.resource_limits();let mut limited=saved.clone();limited.heap.max_live_objects=Some(before.live_objects);
        vm.set_resource_limits(limited).unwrap();
        assert!(matches!(vm.activator_call(&e,&args),Err(Trap::Error(Error::ResourceLimit(_)))));
        assert_eq!(vm.heap.stats(),before);assert_eq!(vm.array_elements(&args[1]).unwrap(),original);assert!(vm.transient_roots.is_empty());
        vm.set_resource_limits(saved).unwrap();
        assert!(vm.activator_call(&e,&args).unwrap().is_some());assert!(vm.transient_roots.is_empty());
    }
    #[test]
    fn activation_work_limit_precedes_constructor_publication(){
        let (mut vm,e,args)=setup();let before=vm.heap.stats();vm.config.max_steps=Some(vm.steps);
        assert!(matches!(vm.activator_call(&e,&args),Err(Trap::Error(Error::ResourceLimit(_)))));
        assert_eq!(vm.heap.stats(),before);assert!(vm.transient_roots.is_empty());
    }
}
