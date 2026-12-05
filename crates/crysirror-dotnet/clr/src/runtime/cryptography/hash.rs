use super::*;
use digest::{Algorithm, Digest, Hmac};

fn kind(name: &str) -> Option<Algorithm> {
    let short=name.strip_prefix(PREFIX)?;
    let short=short.strip_prefix("HMAC").unwrap_or(short);
    let short=short.split('+').next().unwrap_or(short);
    let short=short.strip_suffix("Managed").or_else(|| short.strip_suffix("CryptoServiceProvider")).unwrap_or(short);
    Algorithm::from_name(short)
}
pub(super) fn handles(name: &str) -> bool {
    matches!(name,HASH|KEYED|HMAC|INCREMENTAL) || kind(name).is_some()
}
fn is_hmac(name: &str) -> bool { name.strip_prefix(PREFIX).is_some_and(|v|v.starts_with("HMAC")) }
fn named_algorithm(vm: &Runtime, receiver: &Value) -> VmResult<Option<Algorithm>> {
    let name=get(vm,receiver,ALGORITHM)?;
    if matches!(name,Value::Null) {return Ok(None);}
    Ok(Algorithm::from_name(&vm.get_string(name.as_object()?)?))
}
enum State { Hash(Digest), Mac(Hmac) }
impl State {
    fn fresh(alg:Algorithm,key:Option<&[u8]>) -> VmResult<Self> {
        Ok(match key {Some(key)=>Self::Mac(Hmac::new(alg,key).map_err(algorithm_error)?),None=>Self::Hash(Digest::new(alg))})
    }
    fn read(vm:&Runtime,receiver:&Value) -> VmResult<Self> {
        let state=vm.io_bytes(&get(vm,receiver,STATE)?)?;
        if number(vm,receiver,MAC)?!=0 {Ok(Self::Mac(Hmac::decode(&state).map_err(algorithm_error)?))}
        else {Ok(Self::Hash(Digest::decode(&state).map_err(algorithm_error)?))}
    }
    fn encode(&self)->Vec<u8>{match self {Self::Hash(s)=>s.encode().to_vec(),Self::Mac(s)=>s.encode().to_vec()}}
    fn update(&mut self,data:&[u8])->VmResult<()> {
        match self {Self::Hash(s)=>s.update(data),Self::Mac(s)=>s.update(data)}.map_err(algorithm_error)
    }
    fn finish(&self)->VmResult<Vec<u8>> {match self {Self::Hash(s)=>s.finish(),Self::Mac(s)=>s.finish()}.map_err(algorithm_error)}
}
fn normalized_key(vm:&mut Runtime,alg:Algorithm,key:&[u8])->VmResult<Vec<u8>> {
    work(vm,key.len().saturating_add(alg.block_len()*2))?;
    if key.len()>alg.block_len() {let mut d=Digest::new(alg);d.update(key).map_err(algorithm_error)?;d.finish().map_err(algorithm_error)} else {Ok(key.to_vec())}
}
fn setup(vm:&mut Runtime,receiver:&Value,alg:Algorithm,key:Option<&[u8]>)->VmResult<()> {
    let key=key.map(|key|normalized_key(vm,alg,key)).transpose()?;
    let state=State::fresh(alg,key.as_deref())?;
    let encoded=bytes(vm,&state.encode())?;
    let name=text(vm,alg.name())?;
    let key_value=key.as_ref().map(|k|bytes(vm,k)).transpose()?.unwrap_or(Value::Null);
    let provider_key=key.as_ref().map(|k|bytes(vm,k)).transpose()?.unwrap_or(Value::Null);
    put(vm,receiver,&[(ALGORITHM,name),(STATE,encoded),(KEY,key_value),(PROVIDER_KEY,provider_key),
        (MAC,Value::I32(i32::from(key.is_some()))),(HASH_SIZE,Value::I32(alg.output_len().unwrap_or(0) as i32*8)),
        (BLOCK_SIZE,Value::I32(alg.block_len() as i32)),(HASH_VALUE,Value::Null),(ACTIVE,Value::I32(0)),(DISPOSED,Value::I32(0))])?;
    Ok(())
}
fn change_key(vm:&mut Runtime,receiver:&Value,alg:Algorithm,key:&[u8])->VmResult<()> {
    let normalized=normalized_key(vm,alg,key)?;
    let next=State::fresh(alg,Some(&normalized))?;
    let state=bytes(vm,&next.encode())?;
    let key=bytes(vm,&normalized)?;
    let provider_key=bytes(vm,&normalized)?;
    // The concrete CLR setter replaces its provider and KeyValue only. In
    // particular it preserves HashValue, State and guest-edited size fields.
    put(vm,receiver,&[(STATE,state),(KEY,key),(PROVIDER_KEY,provider_key)])?;
    Ok(())
}
fn fresh_state(vm:&mut Runtime,receiver:&Value)->VmResult<Value> {
    let alg=named_algorithm(vm,receiver)?.ok_or_else(|| invalid("hash provider is not initialized"))?;
    let key=if number(vm,receiver,MAC)?!=0 {Some(vm.io_bytes(&get(vm,receiver,PROVIDER_KEY)?)?)} else {None};
    let state=State::fresh(alg,key.as_deref())?;
    Ok(bytes(vm,&state.encode())?)
}
fn provider_core(vm:&mut Runtime,receiver:&Value,data:&[u8])->VmResult<()> {
    check_open(vm,receiver)?;work(vm,data.len().saturating_add(1))?;
    let mut state=State::read(vm,receiver)?;state.update(data)?;
    let encoded=bytes(vm,&state.encode())?;put(vm,receiver,&[(STATE,encoded)])?;Ok(())
}
fn provider_final(vm:&mut Runtime,receiver:&Value)->VmResult<Value> {
    check_open(vm,receiver)?;work(vm,1)?;
    let data=State::read(vm,receiver)?.finish()?;
    let result=bytes(vm,&data)?;
    let state=fresh_state(vm,receiver)?;
    put(vm,receiver,&[(STATE,state)])?;
    Ok(result)
}
fn append_virtual(vm:&mut Runtime,receiver:&Value,data:&[u8])->VmResult<()> {
    let value=bytes(vm,data)?;
    virtual_call(vm,receiver,HASH,"HashCore",vec![TypeSig::SzArray(Box::new(TypeSig::U1)),TypeSig::I4,TypeSig::I4],TypeSig::Void,
        &[value,Value::I32(0),Value::I32(data.len() as i32)])?;
    Ok(())
}
fn initialize_virtual(vm:&mut Runtime,receiver:&Value)->VmResult<()> {
    virtual_call(vm,receiver,HASH,"Initialize",vec![],TypeSig::Void,&[])?;Ok(())
}
fn intrinsic_virtual(vm:&mut Runtime,receiver:&Value,name:&str,returned:TypeSig)->VmResult<bool> {
    let e=ExternalMethod {owner:vm.builtin_type(HASH),name:name.into(),assembly:usize::MAX,
        method_args:vec![],method_token:None,signature:MethodSig {has_this:true,explicit_this:false,
            generic_arity:0,calling_convention:0,sentinel:None,params:vec![],return_type:returned}};
    match vm.virtual_target(CallTarget::External(std::sync::Arc::new(e)),receiver)? {
        CallTarget::External(e)=>Ok(kind(&vm.base_type_name(&e.owner)?).is_some_and(|alg|!alg.is_xof())),
        _=>Ok(false),
    }
}
fn final_virtual(vm:&mut Runtime,receiver:&Value)->VmResult<Value> {
    if intrinsic_virtual(vm,receiver,"HashFinal",TypeSig::SzArray(Box::new(TypeSig::U1)))? {
        check_open(vm,receiver)?;work(vm,2)?;
        let native_initialize=intrinsic_virtual(vm,receiver,"Initialize",TypeSig::Void)?;
        let data=State::read(vm,receiver)?.finish()?;
        let cached=bytes(vm,&data)?;
        let returned=bytes(vm,&data)?;
        let replacement=fresh_state(vm,receiver)?;
        // A rejected return clone or reset-state allocation cannot discard the
        // input that HashCore already accepted. Guest overrides retain their
        // ordinary virtual-call path and observable side effects.
        put(vm,receiver,&[(STATE,replacement),(HASH_VALUE,cached)])?;
        if !native_initialize {initialize_virtual(vm,receiver)?;}
        return Ok(returned);
    }
    let result=virtual_call(vm,receiver,HASH,"HashFinal",vec![],TypeSig::SzArray(Box::new(TypeSig::U1)),&[])?
        .ok_or_else(||invalid("HashFinal returned void"))?;
    let data=array(vm,&result,"hash")?;
    let returned=bytes(vm,&data)?;
    put(vm,receiver,&[(HASH_VALUE,result)])?;
    initialize_virtual(vm,receiver)?;
    Ok(returned)
}
fn hash_range(vm:&mut Runtime,data:&[u8],offset:&Value,count:&Value,offset_name:&str)->VmResult<(usize,usize)> {
    let offset=offset.as_i32()?;let count=count.as_i32()?;
    if offset<0 {return Err(argument(vm,"System.ArgumentOutOfRangeException",offset_name));}
    if count<0||count as usize>data.len()||offset as usize>data.len()-count as usize {return Err(argument(vm,"System.ArgumentException",""));}
    Ok((offset as usize,count as usize))
}
fn consume_stream(vm:&mut Runtime,stream:&Value,mut consume:impl FnMut(&mut Runtime,&[u8])->VmResult<()>)->VmResult<()> {
    if matches!(stream,Value::Null) {return Err(argument(vm,"System.ArgumentNullException","inputStream"));}
    let buffer=bytes(vm,&[0;4096])?;
    loop {
        let count=virtual_call(vm,stream,"System.IO.Stream","Read",vec![TypeSig::SzArray(Box::new(TypeSig::U1)),TypeSig::I4,TypeSig::I4],TypeSig::I4,
            &[buffer.clone(),Value::I32(0),Value::I32(4096)])?.ok_or_else(||invalid("Stream.Read returned void"))?.as_i32()?;
        if !(0..=4096).contains(&count) {return Err(managed("System.IO.IOException","Stream returned an invalid byte count.").into());}
        if count==0 {break;}
        let data=vm.io_bytes(&buffer)?;consume(vm,&data[..count as usize])?;
    }
    Ok(())
}
fn static_hash(vm:&mut Runtime,e:&ExternalMethod,args:&[Value],p:&[String],ret:&str,alg:Algorithm,mac:bool)->VmResult<Option<Value>> {
    let shift=usize::from(mac);
    if mac && !(p.first().is_some_and(|s|s==BYTE_ARRAY||s==READ_SPAN)) {return Err(unsupported(e));}
    let s=p.get(shift).ok_or_else(||unsupported(e))?;
    let output=&p[shift+1..];
    let allocating=e.name=="HashData" && output.is_empty() && ret==BYTE_ARRAY;
    let direct=e.name=="HashData" && output==[SPAN] && ret==INT;
    let trying=e.name=="TryHashData" && output==[SPAN,"System.Int32&"] && ret==BOOL;
    if !(allocating||direct||trying) || !(s==BYTE_ARRAY||s==READ_SPAN||s=="System.IO.Stream")
        || (trying&&(s!=READ_SPAN || (mac&&p[0]!=READ_SPAN)))
        || (direct&&s==BYTE_ARRAY) {return Err(unsupported(e));}
    let key=if mac {Some(input(vm,&args[0],&p[0],"key")?)} else {None};
    let data=if s=="System.IO.Stream" {None} else {Some(input(vm,&args[shift],s,"source")?)};
    let length=alg.output_len().ok_or_else(||unsupported(e))?;
    if !allocating && capacity(vm,&args[shift+1])?<length {
        if trying {let Value::ByRef(r)=&args[shift+2] else {return Err(invalid("bytesWritten must be byref").into());};vm.write_byref(r,Value::I32(0))?;return Ok(Some(Value::I32(0)));}
        return Err(argument(vm,"System.ArgumentException","destination"));
    }
    let key=key.map(|k|normalized_key(vm,alg,&k)).transpose()?;
    let mut state=State::fresh(alg,key.as_deref())?;
    if let Some(data)=data {work(vm,data.len().saturating_add(1))?;state.update(&data)?;}
    else {consume_stream(vm,&args[shift],|vm,data|{work(vm,data.len())?;state.update(data)})?;}
    let result=state.finish()?;
    if allocating {return Ok(Some(bytes(vm,&result)?));}
    write_span(vm,&args[shift+1],&result)?;
    if trying {let Value::ByRef(r)=&args[shift+2] else {return Err(invalid("bytesWritten must be byref").into());};vm.write_byref(r,Value::I32(length as i32))?;Ok(Some(Value::I32(1)))}
    else {Ok(Some(Value::I32(length as i32)))}
}
fn incremental(vm:&mut Runtime,e:&ExternalMethod,args:&[Value],p:&[String],ret:&str)->VmResult<Option<Value>> {
    if !e.signature.has_this {
        let mac=e.name=="CreateHMAC";
        if ret!=INCREMENTAL || (!mac&&!(e.name=="CreateHash"&&p==[ALGORITHM_NAME]))
            || (mac&&!(p==[ALGORITHM_NAME,BYTE_ARRAY]||p==[ALGORITHM_NAME,READ_SPAN])) {return Err(unsupported(e));}
        let key=if mac {Some(input(vm,&args[1],&p[1],"key")?)} else {None};
        let alg=algorithm(vm,&args[0],"hashAlgorithm")?;
        let object=new(vm,INCREMENTAL,&[])?;setup(vm,&object,alg,key.as_deref())?;return Ok(Some(object));
    }
    if e.name=="Dispose"&&p.is_empty()&&ret==VOID {return dispose(vm,&args[0],true);}
    if e.name=="get_AlgorithmName"&&p.is_empty()&&ret==ALGORITHM_NAME {
        let alg=named_algorithm(vm,&args[0])?.ok_or_else(||invalid("missing hash algorithm"))?;
        return Ok(Some(algorithm_value(vm,alg.name())?));
    }
    if e.name=="get_HashLengthInBytes"&&p.is_empty()&&ret==INT {return Ok(Some(Value::I32(number(vm,&args[0],HASH_SIZE)?/8)));}
    check_open(vm,&args[0])?;
    if e.name=="AppendData"&&ret==VOID {
        let data=if p==[BYTE_ARRAY]||p==[READ_SPAN] {input(vm,&args[1],&p[0],"data")?}
        else if p==[BYTE_ARRAY,INT,INT] {let data=array(vm,&args[1],"data")?;let (offset,count)=range(vm,&data,&args[2],&args[3],"offset","count")?;data[offset..offset+count].to_vec()}
        else {return Err(unsupported(e));};
        provider_core(vm,&args[0],&data)?;return Ok(None);
    }
    let reset=matches!(e.name.as_str(),"GetHashAndReset"|"TryGetHashAndReset");
    let trying=matches!(e.name.as_str(),"TryGetHashAndReset"|"TryGetCurrentHash");
    if !matches!(e.name.as_str(),"GetHashAndReset"|"GetCurrentHash"|"TryGetHashAndReset"|"TryGetCurrentHash") {return Err(unsupported(e));}
    let allocating=p.is_empty()&&ret==BYTE_ARRAY&&!trying;
    let direct=p==[SPAN]&&ret==INT&&!trying;
    if !(allocating||direct||trying&&p==[SPAN,"System.Int32&"]&&ret==BOOL) {return Err(unsupported(e));}
    let length=number(vm,&args[0],HASH_SIZE)? as usize/8;
    if !allocating&&capacity(vm,&args[1])?<length {
        if trying {let Value::ByRef(r)=&args[2] else {return Err(invalid("bytesWritten must be byref").into());};vm.write_byref(r,Value::I32(0))?;return Ok(Some(Value::I32(0)));}
        return Err(argument(vm,"System.ArgumentException","destination"));
    }
    let result=State::read(vm,&args[0])?.finish()?;
    let replacement=if reset {Some(fresh_state(vm,&args[0])?)} else {None};
    let returned=if allocating {Some(bytes(vm,&result)?)} else {None};
    if !allocating {write_span(vm,&args[1],&result)?;}
    if let Some(state)=replacement {put(vm,&args[0],&[(STATE,state)])?;}
    if let Some(value)=returned {return Ok(Some(value));}
    if trying {let Value::ByRef(r)=&args[2] else {return Err(invalid("bytesWritten must be byref").into());};vm.write_byref(r,Value::I32(length as i32))?;Ok(Some(Value::I32(1)))} else {Ok(Some(Value::I32(length as i32)))}
}
fn dispose(vm:&mut Runtime,receiver:&Value,provider:bool)->VmResult<Option<Value>> {
    // Base KeyedHashAlgorithm clears KeyValue; a concrete implementation also
    // releases its provider. CLR retains protected HashValue in both cases.
    let tokens:&[u32]=if provider {&[STATE,PROVIDER_KEY,KEY]} else {&[KEY]};
    let mut arrays=Vec::new();let mut length=0usize;
    for &token in tokens {
        if let Value::Object(object)=get(vm,receiver,token)? {
            if let ObjectData::Array {elements,..}=vm.heap.get(object)? {
                length=length.checked_add(elements.len()).ok_or_else(||Error::ResourceLimit("hash disposal work overflow".into()))?;
                arrays.push(object);
            }
        }
    }
    work(vm,length)?;
    let mut changes=vec![(DISPOSED,Value::I32(1)),(KEY,Value::Null)];
    if provider {changes.extend([(STATE,Value::Null),(PROVIDER_KEY,Value::Null)]);}
    // Admission precedes zeroing, so a resource rejection cannot partially
    // clear a protected key while leaving the receiver marked as open.
    put(vm,receiver,&changes)?;
    for object in arrays {
        if let ObjectData::Array {elements,..}=vm.heap.get_mut(object)? {elements.fill(0,elements.len(),&Value::I32(0))?;}
    }
    Ok(None)
}
fn shake(vm:&mut Runtime,e:&ExternalMethod,args:&[Value],p:&[String],ret:&str,alg:Algorithm)->VmResult<Option<Value>> {
    if !e.signature.has_this {
        if e.name=="get_IsSupported"&&p.is_empty()&&ret==BOOL {return Ok(Some(Value::I32(1)));}
        if e.name!="HashData" {return Err(unsupported(e));}
        let allocating=p.len()==2&&p[1]==INT&&ret==BYTE_ARRAY&&(p[0]==BYTE_ARRAY||p[0]==READ_SPAN||p[0]=="System.IO.Stream");
        let direct=p.len()==2&&p[1]==SPAN&&ret==VOID&&(p[0]==READ_SPAN||p[0]=="System.IO.Stream");
        if !(allocating||direct) {return Err(unsupported(e));}
        let length=if allocating {let n=args[1].as_i32()?;if n<0 {return Err(argument(vm,"System.ArgumentOutOfRangeException","outputLength"));} n as usize} else {capacity(vm,&args[1])?};
        work(vm,length)?;let mut state=Digest::new(alg);
        if p[0]=="System.IO.Stream" {consume_stream(vm,&args[0],|vm,data|{work(vm,data.len())?;state.update(data).map_err(algorithm_error)})?;}
        else {let data=input(vm,&args[0],&p[0],"source")?;work(vm,data.len())?;state.update(&data).map_err(algorithm_error)?;}
        let data=state.digest(length).map_err(algorithm_error)?;
        if allocating {Ok(Some(bytes(vm,&data)?))} else {write_span(vm,&args[1],&data)?;Ok(None)}
    } else {
        if e.name==".ctor"&&p.is_empty()&&ret==VOID {setup(vm,&args[0],alg,None)?;return Ok(None);}
        if e.name=="Dispose"&&p.is_empty()&&ret==VOID {return dispose(vm,&args[0],true);}
        check_open(vm,&args[0])?;
        if e.name=="AppendData"&&ret==VOID&&(p==[BYTE_ARRAY]||p==[READ_SPAN]) {
            let data=input(vm,&args[1],&p[0],"data")?;provider_core(vm,&args[0],&data)?;return Ok(None);
        }
        if !matches!(e.name.as_str(),"GetHashAndReset"|"GetCurrentHash") {return Err(unsupported(e));}
        let allocating=p==[INT]&&ret==BYTE_ARRAY;let direct=p==[SPAN]&&ret==VOID;
        if !(allocating||direct) {return Err(unsupported(e));}
        let length=if allocating {let n=args[1].as_i32()?;if n<0 {return Err(argument(vm,"System.ArgumentOutOfRangeException","outputLength"));}n as usize} else {capacity(vm,&args[1])?};
        work(vm,length)?;let State::Hash(state)=State::read(vm,&args[0])? else {return Err(invalid("SHAKE cannot use HMAC state").into());};
        let result=state.digest(length).map_err(algorithm_error)?;
        let reset=if e.name=="GetHashAndReset" {Some(fresh_state(vm,&args[0])?)} else {None};
        let returned=if allocating {Some(bytes(vm,&result)?)} else {write_span(vm,&args[1],&result)?;None};
        if let Some(state)=reset {put(vm,&args[0],&[(STATE,state)])?;}
        Ok(returned)
    }
}
pub(super) fn call(vm:&mut Runtime,e:&ExternalMethod,args:&[Value],p:&[String],ret:&str,family:&str)->VmResult<Option<Value>> {
    if family==INCREMENTAL {return incremental(vm,e,args,p,ret);}
    let alg=kind(family);
    if let Some(alg)=alg.filter(|a|a.is_xof()) {return shake(vm,e,args,p,ret,alg);}
    if !e.signature.has_this {
        if e.name=="get_IsSupported"&&p.is_empty()&&ret==BOOL&&family.starts_with("System.Security.Cryptography.SHA3_") {return Ok(Some(Value::I32(1)));}
        if e.name=="Create"&&p.is_empty()&&ret==family {
            let Some(alg)=alg else {return Err(managed("System.PlatformNotSupportedException","This platform does not allow the automatic selection of an algorithm.").into());};
            let name=format!("{}+Implementation",family);let object=new(vm,&name,&[])?;setup(vm,&object,alg,None)?;return Ok(Some(object));
        }
        if matches!(e.name.as_str(),"HashData"|"TryHashData") {return static_hash(vm,e,args,p,ret,alg.ok_or_else(||unsupported(e))?,is_hmac(family));}
        return Err(unsupported(e));
    }
    let receiver=&args[0];
    if e.name==".ctor"&&ret==VOID {
        if p.is_empty()&&matches!(family,HASH|KEYED|HMAC) {
            let mut changes=vec![(HASH_SIZE,Value::I32(0)),(ACTIVE,Value::I32(0)),(HASH_VALUE,Value::Null),(DISPOSED,Value::I32(0))];
            if family==HMAC {changes.push((BLOCK_SIZE,Value::I32(64)));}
            put(vm,receiver,&changes)?;return Ok(None);
        }
        let alg=alg.ok_or_else(||unsupported(e))?;
        if !is_hmac(family)&&p.is_empty()&&!family.ends_with("Managed")&&!family.ends_with("CryptoServiceProvider") {
            // Abstract algorithm base constructors initialize their protected
            // size, without inventing a concrete provider for a guest subtype.
            put(vm,receiver,&[(HASH_SIZE,Value::I32(alg.output_len().unwrap() as i32*8)),(ACTIVE,Value::I32(0)),(DISPOSED,Value::I32(0))])?;return Ok(None);
        }
        let key=if is_hmac(family) {
            if p.is_empty() {Some(random::entropy(vm,alg.block_len())?)}
            else if p==[BYTE_ARRAY] || family=="System.Security.Cryptography.HMACSHA1"&&p==[BYTE_ARRAY,BOOL] {Some(array(vm,&args[1],"key")?)}
            else {return Err(unsupported(e));}
        } else if p.is_empty() {None} else {return Err(unsupported(e));};
        setup(vm,receiver,alg,key.as_deref())?;return Ok(None);
    }
    if e.name=="Dispose"&&ret==VOID&&(p.is_empty()||p==[BOOL]) {
        if p.is_empty() {
            virtual_call(vm,receiver,HASH,"Dispose",vec![TypeSig::Bool],TypeSig::Void,&[Value::I32(1)])?;
            suppress_finalize(vm,receiver)?;
            return Ok(None);
        }
        if args[1].as_i32()?==0 {return Ok(None);}
        if family==HASH {put(vm,receiver,&[(DISPOSED,Value::I32(1))])?;return Ok(None);}
        return dispose(vm,receiver,!matches!(family,KEYED|HMAC));
    }
    if e.name=="Clear"&&p.is_empty()&&ret==VOID {virtual_call(vm,receiver,HASH,"Dispose",vec![],TypeSig::Void,&[])?;return Ok(None);}
    if e.name=="get_HashSize"&&p.is_empty()&&ret==INT {return Ok(Some(Value::I32(number(vm,receiver,HASH_SIZE)?)));}
    if p.is_empty()&&ret==BOOL&&matches!(e.name.as_str(),"get_CanReuseTransform"|"get_CanTransformMultipleBlocks") {return Ok(Some(Value::I32(1)));}
    if p.is_empty()&&ret==INT&&matches!(e.name.as_str(),"get_InputBlockSize"|"get_OutputBlockSize") {return Ok(Some(Value::I32(1)));}
    if e.name=="get_Key"&&p.is_empty()&&ret==BYTE_ARRAY&&(family==KEYED||is_hmac(family)) {let value=get(vm,receiver,KEY)?;if matches!(value,Value::Null) {return Ok(Some(Value::Null));}let data=array(vm,&value,"key")?;return Ok(Some(bytes(vm,&data)?));}
    if e.name=="set_Key"&&p==[BYTE_ARRAY]&&ret==VOID&&(family==KEYED||is_hmac(family)) {
        if matches!(args[1],Value::Null)&&matches!(family,KEYED|HMAC) {put(vm,receiver,&[(KEY,Value::Null)])?;return Ok(None);}
        let data=array(vm,&args[1],"value")?;
        if is_hmac(family)&&family!=HMAC&&number(vm,receiver,DISPOSED)?!=0 {return Err(managed("System.NullReferenceException","Object reference not set to an instance of an object.").into());}
        if is_hmac(family)&&family!=HMAC {let alg=kind(family).unwrap();change_key(vm,receiver,alg,&data)?;}
        else {let value=bytes(vm,&data)?;put(vm,receiver,&[(KEY,value)])?;}
        return Ok(None);
    }
    if e.name=="get_HashName"&&p.is_empty()&&ret==STRING&&is_hmac(family) {return Ok(Some(get(vm,receiver,ALGORITHM)?));}
    if e.name=="set_HashName"&&p==[STRING]&&ret==VOID&&is_hmac(family) {
        if matches!(args[1],Value::Null) {return Err(argument(vm,"System.ArgumentNullException","HashName"));}
        let old=get(vm,receiver,ALGORITHM)?;
        if !matches!(old,Value::Null)&&vm.get_string(old.as_object()?)?!=vm.get_string(args[1].as_object()?)? {return Err(managed("System.PlatformNotSupportedException","Changing the hash algorithm name is not supported.").into());}
        put(vm,receiver,&[(ALGORITHM,args[1].clone())])?;return Ok(None);
    }
    if e.name=="get_BlockSizeValue"&&p.is_empty()&&ret==INT&&is_hmac(family) {return Ok(Some(Value::I32(number(vm,receiver,BLOCK_SIZE)?)));}
    if e.name=="set_BlockSizeValue"&&p==[INT]&&ret==VOID&&is_hmac(family) {put(vm,receiver,&[(BLOCK_SIZE,args[1].clone())])?;return Ok(None);}
    if family==HMAC&&match e.name.as_str() {
        "Initialize"=>p.is_empty()&&ret==VOID,
        "HashCore"=>(p==[BYTE_ARRAY,INT,INT]||p==[READ_SPAN])&&ret==VOID,
        "HashFinal"=>p.is_empty()&&ret==BYTE_ARRAY,
        "TryHashFinal"=>p==[SPAN,"System.Int32&"]&&ret==BOOL,
        _=>false,
    } {return Err(managed("System.PlatformNotSupportedException","Cryptographic configuration is not supported by this algorithm base class.").into());}
    if !matches!(e.name.as_str(),"TransformBlock"|"TransformFinalBlock")&&!(e.name=="ComputeHash"&&p==[BYTE_ARRAY,INT,INT]) {check_open(vm,receiver)?;}
    if e.name=="get_Hash"&&p.is_empty()&&ret==BYTE_ARRAY {
        if number(vm,receiver,ACTIVE)?!=0 {return Err(managed("System.Security.Cryptography.CryptographicUnexpectedOperationException","Hash must be finalized before the hash value is retrieved.").into());}
        let value=get(vm,receiver,HASH_VALUE)?;if matches!(value,Value::Null) {return Ok(Some(Value::Null));}
        let data=array(vm,&value,"hash")?;return Ok(Some(bytes(vm,&data)?));
    }
    if e.name=="Initialize"&&p.is_empty()&&ret==VOID {
        let state=fresh_state(vm,receiver)?;put(vm,receiver,&[(STATE,state)])?;return Ok(None);
    }
    if e.name=="HashCore"&&ret==VOID {
        let data=if p==[BYTE_ARRAY,INT,INT] {let data=array(vm,&args[1],"array")?;let (offset,count)=range(vm,&data,&args[2],&args[3],"ibStart","cbSize")?;data[offset..offset+count].to_vec()}
        else if p==[READ_SPAN] {span(vm,&args[1])?} else {return Err(unsupported(e));};
        if named_algorithm(vm,receiver)?.is_none()&&p==[READ_SPAN] {append_virtual(vm,receiver,&data)?;} else {provider_core(vm,receiver,&data)?;}return Ok(None);
    }
    if e.name=="HashFinal"&&p.is_empty()&&ret==BYTE_ARRAY {return Ok(Some(provider_final(vm,receiver)?));}
    if e.name=="TryHashFinal"&&p==[SPAN,"System.Int32&"]&&ret==BOOL {
        let size=if let Some(algorithm)=alg {algorithm.output_len().ok_or_else(||unsupported(e))? as i32}
            else {number(vm,receiver,HASH_SIZE)?/8};
        let Value::ByRef(written)=&args[2] else {return Err(invalid("bytesWritten must be byref").into());};
        if (capacity(vm,&args[1])? as i64)<i64::from(size) {vm.write_byref(written,Value::I32(0))?;return Ok(Some(Value::I32(0)));}
        if alg.is_some() {
            work(vm,1)?;
            let data=State::read(vm,receiver)?.finish()?;
            let replacement=fresh_state(vm,receiver)?;
            write_span(vm,&args[1],&data)?;
            put(vm,receiver,&[(STATE,replacement)])?;
            vm.write_byref(written,Value::I32(size))?;
            return Ok(Some(Value::I32(1)));
        }
        let hash=virtual_call(vm,receiver,HASH,"HashFinal",vec![],TypeSig::SzArray(Box::new(TypeSig::U1)),&[])?.ok_or_else(||invalid("HashFinal returned void"))?;
        let data=array(vm,&hash,"hash")?;
        if data.len() as i64!=i64::from(size) {return Err(managed("System.InvalidOperationException","The implementation of the class is incorrect.").into());}
        write_span(vm,&args[1],&data)?;vm.write_byref(written,Value::I32(size))?;return Ok(Some(Value::I32(1)));
    }
    if e.name=="ComputeHash"&&ret==BYTE_ARRAY {
        if p==["System.IO.Stream"] {if matches!(args[1],Value::Null) {return Err(managed("System.NullReferenceException","Object reference not set to an instance of an object.").into());}consume_stream(vm,&args[1],|vm,data|append_virtual(vm,receiver,data))?;}
        else {let data=if p==[BYTE_ARRAY] {array(vm,&args[1],"buffer")?}
            else if p==[BYTE_ARRAY,INT,INT] {let data=array(vm,&args[1],"buffer")?;let (o,n)=hash_range(vm,&data,&args[2],&args[3],"offset")?;data[o..o+n].to_vec()}
            else {return Err(unsupported(e));};check_open(vm,receiver)?;append_virtual(vm,receiver,&data)?;}
        return Ok(Some(final_virtual(vm,receiver)?));
    }
    if e.name=="TryComputeHash"&&p==[READ_SPAN,SPAN,"System.Int32&"]&&ret==BOOL {
        let size=number(vm,receiver,HASH_SIZE)?/8;
        let Value::ByRef(written)=&args[3] else {return Err(invalid("bytesWritten must be byref").into());};
        if (capacity(vm,&args[2])? as i64)<i64::from(size) {vm.write_byref(written,Value::I32(0))?;return Ok(Some(Value::I32(0)));}
        let source=vm.value_type(&vm.deref(&args[1])?)?;
        virtual_typed_call(vm,receiver,HASH,"HashCore",vec![source],TypeHandle::builtin(1),&[args[1].clone()])?;
        let dest=vm.value_type(&vm.deref(&args[2])?)?;
        let byref=vm.compound_type(TypeHandle::builtin(8),CompoundTypeKind::ByRef)?;
        let success=virtual_typed_call(vm,receiver,HASH,"TryHashFinal",vec![dest,byref],TypeHandle::builtin(2),&[args[2].clone(),args[3].clone()])?.ok_or_else(||invalid("TryHashFinal returned void"))?.as_i32()?;
        if success==0 {return Err(managed("System.InvalidOperationException","The implementation of the class is incorrect.").into());}
        put(vm,receiver,&[(HASH_VALUE,Value::Null)])?;initialize_virtual(vm,receiver)?;return Ok(Some(Value::I32(1)));
    }
    if e.name=="TransformBlock"&&p==[BYTE_ARRAY,INT,INT,BYTE_ARRAY,INT]&&ret==INT {
        let data=array(vm,&args[1],"inputBuffer")?;let (offset,count)=hash_range(vm,&data,&args[2],&args[3],"inputOffset")?;
        check_open(vm,receiver)?;put(vm,receiver,&[(ACTIVE,Value::I32(1))])?;
        // HashCore receives the caller's actual array and range. Guest
        // callbacks may inspect or modify that array, and their exceptions
        // precede Buffer.BlockCopy's destination validation.
        virtual_call(vm,receiver,HASH,"HashCore",vec![TypeSig::SzArray(Box::new(TypeSig::U1)),TypeSig::I4,TypeSig::I4],TypeSig::Void,
            &[args[1].clone(),args[2].clone(),args[3].clone()])?;
        if !matches!(args[4],Value::Null) {
            let out=args[5].as_i32()?;
            if args[1]!=args[4] || offset as i32!=out {
                if out<0 {return Err(argument(vm,"System.ArgumentOutOfRangeException","dstOffset"));}
                let output=array(vm,&args[4],"dst")?;
                if out as usize>output.len()||count>output.len()-out as usize {return Err(argument(vm,"System.ArgumentException",""));}
                // Read after the callback, then copy through this snapshot so
                // overlapping source/destination ranges have memmove behavior.
                let after=array(vm,&args[1],"src")?;
                vm.io_write_array(args[4].as_object()?,out as usize,&after[offset..offset+count])?;
            }
        }
        return Ok(Some(Value::I32(count as i32)));
    }
    if e.name=="TransformFinalBlock"&&p==[BYTE_ARRAY,INT,INT]&&ret==BYTE_ARRAY {
        let data=array(vm,&args[1],"inputBuffer")?;let (offset,count)=hash_range(vm,&data,&args[2],&args[3],"inputOffset")?;
        let returned=bytes(vm,&data[offset..offset+count])?;
        check_open(vm,receiver)?;append_virtual(vm,receiver,&data[offset..offset+count])?;let hash=final_virtual(vm,receiver)?;put(vm,receiver,&[(HASH_VALUE,hash),(ACTIVE,Value::I32(0))])?;return Ok(Some(returned));
    }
    Err(unsupported(e))
}

#[cfg(test)]
#[path = "hash_recovery_tests.rs"]
mod recovery_tests;
