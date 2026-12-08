//! INumberBase conversion negotiation and ordinary managed custom-number slots.
use super::*;

const BASE: &str = "System.Numerics.INumberBase`1";
const BIG: &str = "System.Numerics.BigInteger";
fn operation(name: &str) -> Option<(bool, Option<bool>, Mode)> {
    let mode=if name.ends_with("Checked"){Mode::Checked}else if name.ends_with("Saturating"){Mode::Saturating}else if name.ends_with("Truncating"){Mode::Truncating}else{return None;};
    let prefix=name.trim_end_matches("Checked").trim_end_matches("Saturating").trim_end_matches("Truncating");
    Some(match prefix {"Create"=>(true,None,mode),"TryConvertFrom"=>(false,Some(true),mode),"TryConvertTo"=>(false,Some(false),mode),_=>return None})
}
fn group(name: &str)->Option<bool> {
    Some(match name {
        "System.SByte"|"System.Int16"|"System.Int32"|"System.Int64"|"System.Int128"|"System.IntPtr"|"System.Half"|"System.Single"|"System.Double"=>true,
        "System.Byte"|"System.Char"|"System.UInt16"|"System.UInt32"|"System.UInt64"|"System.UInt128"|"System.UIntPtr"|"System.Decimal"=>false,
        _=>return None,
    })
}
fn builtin(vm:&Runtime,ty:&TypeHandle)->Result<Option<String>> {
    if !ty.is_builtin() || !ty.generic_args.is_empty(){return Ok(None);}
    let name=vm.base_type_name(ty)?;
    Ok((group(&name).is_some()||name==BIG||name==complex::NAME).then_some((name).into()))
}
fn schema(vm:&mut Runtime,e:&ExternalMethod,args:&[Value])->Result<Option<(TypeHandle,TypeHandle,bool,Option<bool>,Mode)>> {
    let Some((create,from,mode))=operation(&e.name) else{return Ok(None);};
    let s=&e.signature;
    if !e.owner.is_builtin()||s.has_this||s.explicit_this||s.calling_convention!=0||s.sentinel.is_some()||s.generic_arity!=1||e.method_args.len()!=1||s.params.len()!=if create{1}else{2}||args.len()!=s.params.len(){return Ok(None);}
    let interface=vm.base_type_name(&e.owner)?==BASE;
    let own=if interface {
        if e.owner.generic_args.len()!=1 {return Ok(None);}e.owner.generic_args[0].clone()
    }else{
        if !create||builtin(vm,&e.owner)?.is_none()||(if vm.base_type_name(&e.owner)?==complex::NAME {complex::schema(vm,e,args,complex::NAME)?.is_none()}else{dev19_schema(vm,e,args)?.is_none()}){return Ok(None);}e.owner.clone()
    };
    let other=e.method_args[0].clone();
    let input=if from==Some(false){&own}else{&other};
    let output=if from==Some(false){&other}else{&own};
    let resolve=|vm:&mut Runtime,sig:&TypeSig| vm.resolve_sig(e.assembly,sig,&e.owner.generic_args,&e.method_args);
    if !body_type(vm,e.assembly,&e.owner.generic_args,&e.method_args,&s.params[0])?||resolve(vm,&s.params[0])?!=*input {return Ok(None);}
    if create {
        if !body_type(vm,e.assembly,&e.owner.generic_args,&e.method_args,&s.return_type)?||resolve(vm,&s.return_type)?!=*output {return Ok(None);}
    }else{
        let TypeSig::ByRef(inner)=&s.params[1] else{return Ok(None);};
        if s.return_type!=TypeSig::Bool||!body_type(vm,e.assembly,&e.owner.generic_args,&e.method_args,inner)?||resolve(vm,inner)?!=*output{return Ok(None);}
    }
    for ty in [&own,&other] {
        if builtin(vm,ty)?.is_some(){continue;}
        let mut iface=vm.builtin_type(BASE);iface.generic_args=(vec![ty.clone()]).into();
        if !vm.type_assignable(ty,&iface)? {return Err(Error::TypeLoad("numeric type argument does not implement INumberBase of itself".into()));}
    }
    Ok(Some((own,other,create,from,mode)))
}
pub(super) fn static_target(vm:&mut Runtime,target:&CallTarget,constraint:&TypeHandle)->Result<Option<CallTarget>> {
    let CallTarget::External(e)=target else{return Ok(None);};
    if primitive_constant_shape(vm,e)?.is_some() && e.owner.generic_args==[constraint.clone()] { return Ok(Some(target.clone())); }
    if !e.owner.is_builtin()||vm.base_type_name(&e.owner)?!=BASE||e.owner.generic_args!=[constraint.clone()]||operation(&e.name).is_none()||e.signature.params.len()>2{return Ok(None);}
    let args=vec![Value::Null;e.signature.params.len()];
    let Some((own,other,create,from,_))=schema(vm,e,&args)? else{return Ok(None);};
    if builtin(vm,constraint)?.is_some(){return Ok(Some(target.clone()));}
    if let Some(body)=vm.interface_implementation(target,constraint)? {
        validate_selected(vm,&body,&own,&other,create,from)?;
        return Ok(Some(body));
    }
    if create{return Ok(Some(target.clone()));}
    Err(managed("System.EntryPointNotFoundException","numeric conversion implementation is missing"))
}
fn body_type(vm:&mut Runtime,assembly:usize,ta:&[TypeHandle],ma:&[TypeHandle],sig:&TypeSig)->Result<bool> {
    Ok(match sig {
        TypeSig::Class(_)|TypeSig::ValueType(_)=>{
            let ty=vm.resolve_sig(assembly,sig,ta,ma)?;
            vm.is_value_type(&ty)?==matches!(sig,TypeSig::ValueType(_))
        },
        TypeSig::GenericInst{is_value_type,args,..}=>{
            let ty=vm.resolve_sig(assembly,sig,ta,ma)?;
            if vm.is_value_type(&ty)?!=*is_value_type{return Ok(false);}
            for arg in args {if !body_type(vm,assembly,ta,ma,arg)?{return Ok(false);}}
            true
        },
        TypeSig::Var(i)=>(*i as usize)<ta.len(),TypeSig::MVar(i)=>(*i as usize)<ma.len(),
        TypeSig::Bool|TypeSig::Char|TypeSig::I1|TypeSig::U1|TypeSig::I2|TypeSig::U2|
        TypeSig::I4|TypeSig::U4|TypeSig::I8|TypeSig::U8|TypeSig::R4|TypeSig::R8|
        TypeSig::I|TypeSig::U|TypeSig::String|TypeSig::Object=>true,
        _=>false,
    })
}
fn validate_selected(vm:&mut Runtime,target:&CallTarget,own:&TypeHandle,other:&TypeHandle,create:bool,from:Option<bool>)->Result<()> {
    let (assembly,signature,ta,ma)=match target {
        CallTarget::Managed(m)=>{
            let definition=vm.assembly(m.assembly)?.method(m.token)?;
            if definition.flags&0x10==0{return Err(invalid("numeric converter implementation is not static"));}
            (m.assembly,definition.signature.clone(),m.type_args.to_vec(),m.method_args.to_vec())
        },
        CallTarget::External(e)=>(e.assembly,e.signature.clone(),e.owner.generic_args.to_vec(),e.method_args.to_vec()),
    };
    let s=&signature;
    if s.has_this||s.explicit_this||s.calling_convention!=0||s.sentinel.is_some()||s.generic_arity!=1||ma.len()!=1||s.params.len()!=if create{1}else{2}{return Err(invalid("numeric converter implementation signature"));}
    let input=if from==Some(false){own}else{other};
    let output=if from==Some(false){other}else{own};
    if !body_type(vm,assembly,&ta,&ma,&s.params[0])?||vm.resolve_sig(assembly,&s.params[0],&ta,&ma)?!=*input{return Err(invalid("numeric converter implementation input"));}
    if create {
        if !body_type(vm,assembly,&ta,&ma,&s.return_type)?||vm.resolve_sig(assembly,&s.return_type,&ta,&ma)?!=*output{return Err(invalid("numeric converter implementation return"));}
    }else{
        let TypeSig::ByRef(inner)=&s.params[1] else{return Err(invalid("numeric converter implementation output byref"));};
        if s.return_type!=TypeSig::Bool||!body_type(vm,assembly,&ta,&ma,inner)?||vm.resolve_sig(assembly,inner,&ta,&ma)?!=*output{return Err(invalid("numeric converter implementation output"));}
    }
    Ok(())
}
fn primitive_constant_shape(vm:&mut Runtime,e:&ExternalMethod)->Result<Option<TypeHandle>> {
    if !matches!(e.name.as_str(),"get_One"|"get_Zero"|"get_Radix") || !e.owner.is_builtin() || vm.base_type_name(&e.owner)?!=BASE || e.owner.generic_args.len()!=1 {return Ok(None);}
    let ty=e.owner.generic_args[0].clone();
    let Some(name)=builtin(vm,&ty)? else{return Ok(None);};
    if Kind::from_name(&name).is_some() || name==BIG || name==complex::NAME {return Ok(None);}
    let s=&e.signature;
    if s.has_this||s.explicit_this||s.calling_convention!=0||s.sentinel.is_some()||s.generic_arity!=0||!s.params.is_empty()||!e.method_args.is_empty()||!sig_valid(vm,e,&s.return_type){return Ok(None);}
    let result=vm.resolve_sig(e.assembly,&s.return_type,&e.owner.generic_args,&[])?;
    if result!=if e.name=="get_Radix" {TypeHandle::builtin(8)}else{ty.clone()}{return Ok(None);}
    Ok(Some(ty))
}
fn validate_value(vm:&mut Runtime,value:&Value,ty:&TypeHandle)->Result<()> {
    if let Some(name)=builtin(vm,ty)? {
        if name==complex::NAME {if complex::read(vm,value)?.is_none(){return Err(invalid("Complex numeric payload"));}}
        else if name==BIG {if !big_integer::numeric_valid(vm,value)?{return Err(invalid("BigInteger numeric payload"));}}
        else {operations::source(vm,value,&name)?;}
        return Ok(());
    }
    let value=vm.deref(value)?;
    if matches!(value,Value::Null) && !vm.is_value_type(ty)? {return Ok(());}
    let actual=vm.value_type(&value)?;
    if actual!=*ty {return Err(invalid("custom numeric value identity"));}
    Ok(())
}
pub(super) fn output(vm:&mut Runtime,input:&Value,ty:&TypeHandle)->Result<ManagedByRef> {
    let Value::ByRef(address)=input else{return Err(invalid("numeric conversion output requires byref"));};
    vm.validate_memory_view_output(address,Some(ty))?;
    let mut root=address;
    while let ManagedByRef::StructField{parent,..}=root{root=parent;}
    if matches!(root,ManagedByRef::StringElement{..})||matches!(root,ManagedByRef::Static(field) if field.owner.is_builtin()){return Err(invalid("numeric conversion output is readonly"));}
    match address {
        ManagedByRef::ArrayElement{array,..}=>match vm.heap.get(*array)? {ObjectData::Array{element_type,..} if element_type==ty=>{},_=>return Err(invalid("numeric conversion output array identity"))},
        ManagedByRef::Boxed(object)=>match vm.heap.get(*object)? {ObjectData::Boxed{ty:actual,..} if actual==ty=>{},_=>return Err(invalid("numeric conversion output boxed identity"))},
        _=>{},
    }
    let current=vm.read_byref(address)?;validate_value(vm,&current,ty)?;
    Ok(address.clone())
}
fn decimal_from(vm:&mut Runtime,source:&str,numeric:Source,mode:Mode)->Result<Value> {
    let maximum=(1u128<<96)-1;
    match numeric {
        Source::Signed(n)=>{
            let magnitude=n.unsigned_abs();if mode==Mode::Checked&&magnitude>maximum{return Err(overflow());}
            let n=magnitude.min(maximum);Ok(decimal::from_integer_words(vm,[n as u32,(n>>32) as u32,(n>>64) as u32],numeric_negative(numeric)))
        },
        Source::Unsigned(n)=>{
            if mode==Mode::Checked&&n>maximum{return Err(overflow());}let n=n.min(maximum);Ok(decimal::from_integer_words(vm,[n as u32,(n>>32) as u32,(n>>64) as u32],false))
        },
        Source::Float(n)=>{
            if mode!=Mode::Checked {
                if n.is_nan(){return Ok(decimal::numeric_nan_zero(vm));}
                if n >= maximum as f64 || n <= -(maximum as f64) {return Ok(decimal::from_integer_words(vm,[u32::MAX;3],n<0.0));}
            }
            if source=="System.Double" {decimal::from_numeric_double(vm,n)}else{decimal::from_numeric_single(vm,n as f32)}
        },
    }
}
fn numeric_negative(source:Source)->bool {matches!(source,Source::Signed(n) if n<0)}
pub(super) fn convert(vm:&mut Runtime,input:&Value,source:&str,target:&str,mode:Mode)->Result<Value> {
    if source==complex::NAME||target==complex::NAME {return complex::conversion(vm,input,source,target,mode)?.ok_or_else(||Error::Unsupported("Complex numeric conversion target".into()));}
    if source==BIG||target==BIG {return big_integer::numeric_conversion(vm,input,source,target,mode)?.ok_or_else(||Error::Unsupported("BigInteger numeric conversion target".into()));}
    if source=="System.Decimal" && matches!(target,"System.Half"|"System.Single"|"System.Double") {
        return Ok(match target {
            "System.Half"=>{let float=decimal::numeric_single(vm,input)?;value(vm,Number{kind:Kind::Half,bits:u128::from(half::from_single(float))})},
            "System.Single"=>Value::F32(decimal::numeric_single(vm,input)?),
            _=>Value::F64(decimal::numeric_double(vm,input)?),
        });
    }
    let numeric=operations::source(vm,input,source)?;
    if target=="System.Decimal" {return decimal_from(vm,source,numeric,mode);}
    let mode=if mode!=Mode::Checked&&(source=="System.Decimal"||matches!(numeric,Source::Float(_))){Mode::Saturating}else{mode};
    if let Some(kind)=Kind::from_name(target) {return Ok(value(vm,operations::to_fixed(kind,numeric,mode)?));}
    if let Source::Float(n)=numeric {
        if n.is_nan() && mode!=Mode::Checked {
            if let Some((signed,width))=operations::primitive_shape(target) {
                // Selected CoreCLR8 scalar conv.i4/conv.i8 invalid result.
                let bits=if signed && width>=32 {(1u128<<(width-1)).wrapping_neg()}else{0};
                return operations::primitive_value(target,bits);
            }
        }
    }
    operations::to_primitive(target,numeric,mode)
}
fn supported(receiver:&str,other:&str,from:bool)->bool {
    if receiver==other{return false;}
    if receiver==complex::NAME{return group(other).is_some()||!from&&other==BIG;}
    if other==complex::NAME{return receiver==BIG&&!from;}
    if receiver==BIG{return group(other).is_some();}
    if other==BIG{return false;}
    match (group(receiver),group(other)){(Some(a),Some(b))=>if from{a==b}else{a!=b},_=>false}
}
fn attempt(vm:&mut Runtime,assembly:usize,receiver:&TypeHandle,other:&TypeHandle,from:bool,mode:Mode,input:&Value,output:&ManagedByRef)->VmResult<bool> {
    let output_type=if from{receiver}else{other};
    if let Some(receiver_name)=builtin(vm,receiver)? {
        let other_name=builtin(vm,other)?;
        if other_name.as_ref().is_some_and(|other|supported(&receiver_name,other,from)) {
            let other_name=other_name.unwrap();
            let(source,target)=if from{(other_name.as_str(),receiver_name.as_str())}else{(receiver_name.as_str(),other_name.as_str())};
            let value=convert(vm,input,source,target,mode)?;vm.write_byref(output,value)?;return Ok(true);
        }
        let zero=vm.default_value(output_type)?;vm.write_byref(output,zero)?;return Ok(false);
    }
    let suffix=match mode{Mode::Checked=>"Checked",Mode::Saturating=>"Saturating",Mode::Truncating=>"Truncating"};
    let mut owner=vm.builtin_type(BASE);owner.generic_args=(vec![receiver.clone()]).into();
    let e=ExternalMethod{owner,name:format!("TryConvert{}{suffix}",if from{"From"}else{"To"}),assembly,method_token:None,method_args:vec![other.clone()],signature:MethodSig{
        has_this:false,explicit_this:false,generic_arity:1,calling_convention:0,sentinel:None,return_type:TypeSig::Bool,
        params:if from{vec![TypeSig::MVar(0),TypeSig::ByRef(Box::new(TypeSig::Var(0)))]}else{vec![TypeSig::Var(0),TypeSig::ByRef(Box::new(TypeSig::MVar(0)))]},
    }};
    let target=vm.constrained_static_target(CallTarget::External(std::sync::Arc::new(e)),receiver)?;
    let result=vm.invoke_target(target,vec![input.clone(),Value::ByRef(output.clone())])?.ok_or_else(||invalid("numeric converter returned void"))?;
    let result=result.as_i32()?!=0;
    let value=vm.read_byref(output)?;validate_value(vm,&value,output_type)?;
    Ok(result)
}
pub(super) fn call(vm:&mut Runtime,e:&ExternalMethod,args:&[Value],owner:&str)->Option<VmResult<Option<Value>>> {
    if owner==BASE && matches!(e.name.as_str(),"get_One"|"get_Zero"|"get_Radix") {
        match primitive_constant_shape(vm,e) {
            Ok(Some(ty)) => return Some((||{
                if !args.is_empty(){return Err(unsupported(e));}charge(vm,1)?;
                if e.name=="get_Radix" {return Ok(Some(Value::I32(if vm.base_type_name(&ty)?=="System.Decimal"{10}else{2})));}
                if e.name=="get_Zero" {return Ok(Some(vm.default_value(&ty)?));}
                let name=vm.base_type_name(&ty)?;Ok(Some(convert(vm,&Value::I32(1),"System.Int32",&name,Mode::Checked)?))
            })()),
            Err(error)=>return Some(Err(error.into())),
            Ok(None)=>{},
        }
    }
    if operation(&e.name).is_none() || !(owner==BASE||group(owner).is_some()||owner==BIG||owner==complex::NAME){return None;}
    Some((||{
        let Some((own,other,create,from,mode))=schema(vm,e,args)? else{return Err(unsupported(e));};
        charge(vm,1)?;
        let input_type=if from==Some(false){&own}else{&other};validate_value(vm,&args[0],input_type)?;
        if !create {
            let from=from.unwrap();let output_type=if from{&own}else{&other};
            let address=output(vm,&args[1],output_type)?;
            return Ok(Some(Value::I32(i32::from(attempt(vm,e.assembly,&own,&other,from,mode,&args[0],&address)?))));
        }
        if own==other{return Ok(Some(vm.deref(&args[0])?));}
        let zero=vm.default_value(&own)?;
        let object=vm.heap.allocate(ObjectData::Array{element_type:own.clone(),lengths:vec![1],lower_bounds:vec![0],elements:vec![zero].into()})?;
        let root=vm.heap.root(object)?;
        let address=ManagedByRef::ArrayElement{array:object,index:0};
        let success=attempt(vm,e.assembly,&own,&other,true,mode,&args[0],&address)? || attempt(vm,e.assembly,&other,&own,false,mode,&args[0],&address)?;
        let result=if success {Ok(Some(vm.read_byref(&address)?))}else{Err(managed("System.NotSupportedException","numeric conversion is not supported by either type").into())};
        drop(root);result
    })())
}
