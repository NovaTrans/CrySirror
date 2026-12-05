use super::*;
use digest::{Algorithm, Hmac, PreparedHmac};

fn limit(message: &str) -> Trap { Error::ResourceLimit(message.into()).into() }
fn add(a: usize, b: usize) -> VmResult<usize> { a.checked_add(b).ok_or_else(|| limit("KDF work overflow")) }
fn mul(a: usize, b: usize) -> VmResult<usize> { a.checked_mul(b).ok_or_else(|| limit("KDF work overflow")) }
fn buffer(length: usize) -> VmResult<Vec<u8>> {
    let mut result=Vec::new();
    result.try_reserve_exact(length).map_err(|_| limit("KDF output allocation failed"))?;
    result.resize(length,0); Ok(result)
}
fn output_check(vm: &Runtime, length: usize) -> VmResult<()> {
    vm.heap.check_array_allocation(length,1,&Value::I32(0))?; Ok(())
}
fn positive(vm: &mut Runtime, value: i32, param: &str) -> VmResult<usize> {
    if value<=0 { Err(argument(vm,"System.ArgumentOutOfRangeException",param)) } else {Ok(value as usize)}
}
fn nonnegative(vm: &mut Runtime, value: i32, param: &str) -> VmResult<usize> {
    if value<0 { Err(argument(vm,"System.ArgumentOutOfRangeException",param)) } else {Ok(value as usize)}
}
fn salt_length(length: usize) -> VmResult<()> {
    if length.checked_add(4).is_none_or(|v|v>i32::MAX as usize) {
        return Err(managed("System.OverflowException","Arithmetic operation resulted in an overflow.").into());
    } Ok(())
}
fn hash_name(vm: &Runtime, value: &Value) -> Result<Option<String>> {
    let value=get(vm,value,NAME)?;
    if matches!(value,Value::Null) {Ok(None)} else {Ok(Some(vm.get_string(value.as_object()?)?))}
}
fn exact_algorithm(name: &str, md5: bool) -> Option<Algorithm> {
    let algorithm=match name {
        "SHA1"=>Algorithm::Sha1,"SHA256"=>Algorithm::Sha256,"SHA384"=>Algorithm::Sha384,
        "SHA512"=>Algorithm::Sha512,"SHA3-256"=>Algorithm::Sha3_256,
        "SHA3-384"=>Algorithm::Sha3_384,"SHA3-512"=>Algorithm::Sha3_512,
        "MD5" if md5=>Algorithm::Md5,_=>return None,
    }; Some(algorithm)
}
fn pbkdf_algorithm(vm: &mut Runtime, value: Option<&Value>, constructor: bool) -> VmResult<Algorithm> {
    let Some(value)=value else {return Ok(Algorithm::Sha1)};
    let name=hash_name(vm,value)?;
    if !constructor {
        if name.is_none() {return Err(argument(vm,"System.ArgumentNullException","hashAlgorithm"));}
        if name.as_deref()==Some("") {return Err(argument(vm,"System.ArgumentException","hashAlgorithm"));}
    }
    name.as_deref().and_then(|name|exact_algorithm(name,false))
        .ok_or_else(||crypto_error("Unknown hash algorithm."))
}
fn hkdf_algorithm(vm: &mut Runtime, value: &Value) -> VmResult<Algorithm> {
    hash_name(vm,value)?.as_deref().and_then(|name|exact_algorithm(name,true))
        .ok_or_else(||argument(vm,"System.ArgumentOutOfRangeException","hashAlgorithmName"))
}
fn text_units(vm: &mut Runtime, value: &Value, shape: &str, param: &str) -> VmResult<Vec<u16>> {
    if shape==STRING {
        if matches!(vm.deref(value)?,Value::Null) {return Err(argument(vm,"System.ArgumentNullException",param));}
        Ok(vm.string_value(value)?)
    } else {
        let (element,values)=vm.span_elements(value)?;
        if element!=TypeHandle::builtin(3) {return Err(invalid("KDF password requires a character span").into());}
        values.iter().map(|v|v.as_i32().map(|n|n as u16).map_err(Trap::from)).collect()
    }
}
fn encode_password(vm: &mut Runtime, units: &[u16], strict: bool) -> VmResult<Vec<u8>> {
    work(vm,units.len())?;
    if strict {
        String::from_utf16(units).map(String::into_bytes).map_err(|_| {
            managed("System.Text.EncoderFallbackException","Unable to translate Unicode character to UTF-8.").into()
        })
    } else {Ok(String::from_utf16_lossy(units).into_bytes())}
}
fn prepare_cost(algorithm: Algorithm, key_length: usize) -> VmResult<usize> {
    let block=algorithm.block_len();
    let normalize=if key_length>block {add(key_length,mul(block,2)?)?} else {key_length};
    add(normalize,mul(block,2)?)
}
fn mac_cost(algorithm: Algorithm, input: usize) -> VmResult<usize> {
    add(add(input,algorithm.output_len().unwrap())?,mul(algorithm.block_len(),2)?)
}
fn pbkdf_work(algorithm: Algorithm, salt_length: usize, iterations: usize, blocks: usize) -> VmResult<usize> {
    let hash=algorithm.output_len().unwrap();
    let first=mac_cost(algorithm,add(salt_length,4)?)?;
    let subsequent=mul(iterations-1,add(mac_cost(algorithm,hash)?,hash)?)?;
    mul(blocks,add(first,subsequent)?)
}
fn prepared(vm: &mut Runtime, algorithm: Algorithm, key: &[u8]) -> VmResult<PreparedHmac> {
    work(vm,prepare_cost(algorithm,key.len())?)?;
    PreparedHmac::new(algorithm,key).map_err(algorithm_error)
}
fn block(base: &Hmac, salt: &[u8], iterations: usize, index: u32) -> VmResult<Vec<u8>> {
    let mut state=base.clone();
    state.update(salt).map_err(algorithm_error)?;
    state.update(&index.to_be_bytes()).map_err(algorithm_error)?;
    let mut u=state.finish().map_err(algorithm_error)?;
    let mut result=u.clone();
    for _ in 1..iterations {
        let mut state=base.clone();
        state.update(&u).map_err(algorithm_error)?;
        u=state.finish().map_err(algorithm_error)?;
        for (left,right) in result.iter_mut().zip(&u) {*left^=*right;}
    }
    Ok(result)
}
fn pbkdf(vm: &mut Runtime, algorithm: Algorithm, password: &[u8], salt: &[u8], iterations: usize, length: usize) -> VmResult<Vec<u8>> {
    output_check(vm,length)?;
    if length==0 {return Ok(Vec::new())}
    let hash=algorithm.output_len().unwrap();
    let blocks=length.div_ceil(hash);
    if blocks>u32::MAX as usize {return Err(crypto_error("The maximum number of bytes has been extracted."));}
    work(vm,add(prepare_cost(algorithm,password.len())?,pbkdf_work(algorithm,salt.len(),iterations,blocks)?)?)?;
    let base=PreparedHmac::new(algorithm,password).map_err(algorithm_error)?.begin();
    let mut result=buffer(length)?;
    for (i,out) in result.chunks_mut(hash).enumerate() {
        let value=block(&base,salt,iterations,(i+1) as u32)?;
        out.copy_from_slice(&value[..out.len()]);
    }
    Ok(result)
}
fn constructor(vm: &mut Runtime, e: &ExternalMethod, args: &[Value], p: &[String]) -> VmResult<Option<Value>> {
    let byte_password=p==[BYTE_ARRAY,BYTE_ARRAY,INT] || p==[BYTE_ARRAY,BYTE_ARRAY,INT,ALGORITHM_NAME];
    let string_salt=p==[STRING,BYTE_ARRAY] || p==[STRING,BYTE_ARRAY,INT] || p==[STRING,BYTE_ARRAY,INT,ALGORITHM_NAME];
    let random_salt=p==[STRING,INT] || p==[STRING,INT,INT] || p==[STRING,INT,INT,ALGORITHM_NAME];
    if !(byte_password||string_salt||random_salt) {return Err(unsupported(e));}
    let iterations=if p.len()>=3 {args[3].as_i32()?} else {1000};
    let (password,salt,iterations)=if random_salt {
        let length=nonnegative(vm,args[2].as_i32()?,"saltSize")?;
        let iterations=positive(vm,iterations,"iterations")?;
        salt_length(length)?;
        output_check(vm,add(length,4)?)?;
        let salt=random::entropy(vm,length)?;
        let units=text_units(vm,&args[1],STRING,"s")?;
        (encode_password(vm,&units,false)?,salt,iterations)
    } else {
        let password=if byte_password {array(vm,&args[1],"password")?}
            else {let units=text_units(vm,&args[1],STRING,"password")?;encode_password(vm,&units,false)?};
        let salt=array(vm,&args[2],"salt")?;
        let iterations=positive(vm,iterations,"iterations")?;
        salt_length(salt.len())?;
        (password,salt,iterations)
    };
    let algorithm=pbkdf_algorithm(vm,if p.len()==4 {Some(&args[4])} else {None},true)?;
    let base=prepared(vm,algorithm,&password)?;
    // Every managed allocation is prepared before publishing any receiver field.
    let state=bytes(vm,&base.begin().encode())?;
    let salt=bytes(vm,&salt)?;
    let remainder=bytes(vm,&[])?;
    let name=text(vm,algorithm.name())?;
    put(vm,&args[0],&[(ALGORITHM,name),(STATE,state),(SALT,salt),
        (ITERATIONS,Value::I32(iterations as i32)),(BLOCK,Value::I64(0)),(REMAINDER,remainder),
        (BLOCK_SIZE,Value::I32(algorithm.output_len().unwrap() as i32)),(DISPOSED,Value::I32(0))])?;
    Ok(None)
}
fn reset(vm: &mut Runtime, receiver: &Value, additional: &[(u32,Value)]) -> VmResult<()> {
    let empty=bytes(vm,&[])?;
    let mut changes=Vec::from(additional);
    changes.push((BLOCK,Value::I64(0)));
    changes.push((REMAINDER,empty));
    put(vm,receiver,&changes)?; Ok(())
}
fn instance_algorithm(vm: &Runtime, receiver: &Value) -> VmResult<Algorithm> {
    let name=get(vm,receiver,ALGORITHM)?;
    exact_algorithm(&vm.get_string(name.as_object()?)?,false)
        .ok_or_else(||invalid("invalid Rfc2898DeriveBytes algorithm").into())
}
fn get_bytes(vm: &mut Runtime, receiver: &Value, count: i32) -> VmResult<Option<Value>> {
    let count=positive(vm,count,"cb")?;
    output_check(vm,count)?;
    let algorithm=instance_algorithm(vm,receiver)?;
    let remainder=vm.io_bytes(&get(vm,receiver,REMAINDER)?)?;
    let used=count.min(remainder.len());
    let missing=count-used;
    let blocks=missing.div_ceil(algorithm.output_len().unwrap());
    let completed=get(vm,receiver,BLOCK)?.as_i64()?;
    if completed<0 || completed>u32::MAX as i64 {return Err(invalid("invalid KDF block cursor").into());}
    let completed=completed as u32;
    if blocks>u32::MAX as usize-completed as usize {return Err(crypto_error("The maximum number of bytes has been extracted."));}
    let state=get(vm,receiver,STATE)?;
    if missing>0 && matches!(state,Value::Null) {
        // CLR consumes any saved (zeroed) suffix before the disposed provider
        // raises NullReferenceException. Resource failures still commit nothing.
        let _unused_output=bytes(vm,&buffer(count)?)?;
        if used>0 {let empty=bytes(vm,&[])?;put(vm,receiver,&[(REMAINDER,empty)])?;}
        return Err(managed("System.NullReferenceException","Object reference not set to an instance of an object.").into());
    }
    let iterations=number(vm,receiver,ITERATIONS)?;
    if iterations<=0 {return Err(invalid("invalid KDF iteration state").into());}
    let salt=vm.io_bytes(&get(vm,receiver,SALT)?)?;
    work(vm,add(count,pbkdf_work(algorithm,salt.len(),iterations as usize,blocks)?)?)?;
    let mut output=buffer(count)?;
    output[..used].copy_from_slice(&remainder[..used]);
    let mut next_remainder=remainder[used..].to_vec();
    if missing>0 {
        let base=Hmac::decode(&vm.io_bytes(&state)?).map_err(algorithm_error)?;
        if base.algorithm()!=algorithm {return Err(invalid("KDF algorithm/state mismatch").into());}
        for (index,out) in output[used..].chunks_mut(algorithm.output_len().unwrap()).enumerate() {
            let derived=block(&base,&salt,iterations as usize,completed+index as u32+1)?;
            out.copy_from_slice(&derived[..out.len()]);
            if out.len()<derived.len() {next_remainder=derived[out.len()..].to_vec();}
        }
    }
    let result=bytes(vm,&output)?;
    let remainder=bytes(vm,&next_remainder)?;
    put(vm,receiver,&[(BLOCK,Value::I64(i64::from(completed)+blocks as i64)),(REMAINDER,remainder)])?;
    Ok(Some(result))
}
fn clear_array(vm: &mut Runtime, value: &Value) -> Result<()> {
    if matches!(value,Value::Null) {return Ok(())}
    let ObjectData::Array{elements,..}=vm.heap.get_mut(value.as_object()?)? else {return Err(invalid("KDF state array required"));};
    elements.fill(0,elements.len(),&Value::I32(0))?;
    Ok(())
}
fn dispose(vm: &mut Runtime, receiver: &Value) -> VmResult<()> {
    let state=get(vm,receiver,STATE)?;let salt=get(vm,receiver,SALT)?;let remainder=get(vm,receiver,REMAINDER)?;
    let mut count=0;
    for value in [&state,&salt,&remainder] {
        if !matches!(value,Value::Null) {count=add(count,vm.io_bytes(value)?.len())?;}
    }
    work(vm,count)?;
    put(vm,receiver,&[(STATE,Value::Null),(DISPOSED,Value::I32(1))])?;
    clear_array(vm,&state)?;clear_array(vm,&salt)?;clear_array(vm,&remainder)?;Ok(())
}
fn public_dispose(vm: &mut Runtime, receiver: &Value) -> VmResult<Option<Value>> {
    virtual_call(vm,receiver,DERIVE_BYTES,"Dispose",vec![TypeSig::Bool],TypeSig::Void,&[Value::I32(1)])?;
    let method=ExternalMethod {owner:vm.builtin_type("System.GC"),name:"SuppressFinalize".into(),
        assembly:usize::MAX,method_args:vec![],method_token:None,
        signature:MethodSig {has_this:false,explicit_this:false,generic_arity:0,calling_convention:0,
            sentinel:None,params:vec![TypeSig::Object],return_type:TypeSig::Void}};
    vm.gc_call(&method,&[receiver.clone()])
}
fn static_pbkdf(vm: &mut Runtime,e: &ExternalMethod,args: &[Value],p: &[String],ret: &str) -> VmResult<Option<Value>> {
    let allocated=(p==[BYTE_ARRAY,BYTE_ARRAY,INT,ALGORITHM_NAME,INT]
        ||p==[STRING,BYTE_ARRAY,INT,ALGORITHM_NAME,INT]
        ||p==[READ_SPAN,READ_SPAN,INT,ALGORITHM_NAME,INT]
        ||p==[CHAR_SPAN,READ_SPAN,INT,ALGORITHM_NAME,INT])&&ret==BYTE_ARRAY;
    let direct=(p==[READ_SPAN,READ_SPAN,SPAN,INT,ALGORITHM_NAME]
        ||p==[CHAR_SPAN,READ_SPAN,SPAN,INT,ALGORITHM_NAME])&&ret==VOID;
    if !(allocated||direct) {return Err(unsupported(e));}
    let is_text=p[0]==STRING||p[0]==CHAR_SPAN;
    let units=if is_text {Some(text_units(vm,&args[0],&p[0],"password")?)} else {None};
    let password=if is_text {None} else {Some(input(vm,&args[0],&p[0],"password")?)};
    let salt=input(vm,&args[1],&p[1],"salt")?;
    let (iterations,length,algorithm)=if allocated {
        let raw_iterations=args[2].as_i32()?;let raw_length=args[4].as_i32()?;
        let (iterations,length)=if is_text {
            let length=nonnegative(vm,raw_length,"outputLength")?;
            (positive(vm,raw_iterations,"iterations")?,length)
        } else {
            let iterations=positive(vm,raw_iterations,"iterations")?;
            (iterations,nonnegative(vm,raw_length,"outputLength")?)
        };
        (iterations,length,pbkdf_algorithm(vm,Some(&args[3]),false)?)
    } else {
        let iterations=positive(vm,args[3].as_i32()?,"iterations")?;
        let algorithm=pbkdf_algorithm(vm,Some(&args[4]),false)?;
        (iterations,capacity(vm,&args[2])?,algorithm)
    };
    output_check(vm,length)?;
    let result=if length==0 {Vec::new()} else {
        let password=if let Some(units)=units {encode_password(vm,&units,true)?} else {password.unwrap()};
        pbkdf(vm,algorithm,&password,&salt,iterations,length)?
    };
    if allocated {Ok(Some(bytes(vm,&result)?))} else {write_span(vm,&args[2],&result)?;Ok(None)}
}
fn optional_array(vm: &mut Runtime, value: &Value, param: &str) -> VmResult<Vec<u8>> {
    if matches!(vm.deref(value)?,Value::Null) {Ok(Vec::new())} else {array(vm,value,param)}
}
fn extract(vm: &mut Runtime, algorithm: Algorithm, ikm: &[u8], salt: &[u8]) -> VmResult<Vec<u8>> {
    work(vm,add(prepare_cost(algorithm,salt.len())?,mac_cost(algorithm,ikm.len())?)?)?;
    PreparedHmac::new(algorithm,salt).map_err(algorithm_error)?.mac(ikm).map_err(algorithm_error)
}
fn expand(vm: &mut Runtime, algorithm: Algorithm, prk: &[u8], info: &[u8], length: usize) -> VmResult<Vec<u8>> {
    let hash=algorithm.output_len().unwrap();
    if prk.len()<hash {return Err(argument(vm,"System.ArgumentException","prk"));}
    let blocks=length.div_ceil(hash);
    let first=mac_cost(algorithm,add(info.len(),1)?)?;
    let following=mac_cost(algorithm,add(add(info.len(),1)?,hash)?)?;
    let cost=add(prepare_cost(algorithm,prk.len())?,add(first,mul(blocks-1,following)?)?)?;
    work(vm,cost)?;
    output_check(vm,length)?;
    let base=PreparedHmac::new(algorithm,prk).map_err(algorithm_error)?;
    let mut previous=Vec::new();
    let mut output=buffer(length)?;
    for (index,chunk) in output.chunks_mut(hash).enumerate() {
        let mut state=base.begin();
        state.update(&previous).map_err(algorithm_error)?;
        state.update(info).map_err(algorithm_error)?;
        state.update(&[(index+1) as u8]).map_err(algorithm_error)?;
        previous=state.finish().map_err(algorithm_error)?;
        chunk.copy_from_slice(&previous[..chunk.len()]);
    }
    Ok(output)
}
fn hkdf(vm: &mut Runtime,e: &ExternalMethod,args: &[Value],p: &[String],ret: &str) -> VmResult<Option<Value>> {
    let array_extract=e.name=="Extract"&&p==[ALGORITHM_NAME,BYTE_ARRAY,BYTE_ARRAY]&&ret==BYTE_ARRAY;
    let span_extract=e.name=="Extract"&&p==[ALGORITHM_NAME,READ_SPAN,READ_SPAN,SPAN]&&ret==INT;
    let array_expand=e.name=="Expand"&&p==[ALGORITHM_NAME,BYTE_ARRAY,INT,BYTE_ARRAY]&&ret==BYTE_ARRAY;
    let span_expand=e.name=="Expand"&&p==[ALGORITHM_NAME,READ_SPAN,SPAN,READ_SPAN]&&ret==VOID;
    let array_derive=e.name=="DeriveKey"&&p==[ALGORITHM_NAME,BYTE_ARRAY,INT,BYTE_ARRAY,BYTE_ARRAY]&&ret==BYTE_ARRAY;
    let span_derive=e.name=="DeriveKey"&&p==[ALGORITHM_NAME,READ_SPAN,SPAN,READ_SPAN,READ_SPAN]&&ret==VOID;
    if !(array_extract||span_extract||array_expand||span_expand||array_derive||span_derive) {return Err(unsupported(e));}
    let arrays=array_extract||array_expand||array_derive;
    let key=if arrays {array(vm,&args[1],if array_expand {"prk"} else {"ikm"})?} else {span(vm,&args[1])?};
    let allocated_length=if array_expand||array_derive {Some(positive(vm,args[2].as_i32()?,"outputLength")?)} else {None};
    let algorithm=hkdf_algorithm(vm,&args[0])?;
    let hash=algorithm.output_len().unwrap();
    if array_extract||span_extract {
        let salt=if array_extract {optional_array(vm,&args[2],"salt")?} else {span(vm,&args[2])?};
        if span_extract&&capacity(vm,&args[3])?<hash {return Err(argument(vm,"System.ArgumentException","prk"));}
        let result=extract(vm,algorithm,&key,&salt)?;
        if array_extract {return Ok(Some(bytes(vm,&result)?))}
        write_span(vm,&args[3],&result)?;return Ok(Some(Value::I32(hash as i32)));
    }
    let length=if let Some(length)=allocated_length {
        if length>255*hash {return Err(argument(vm,"System.ArgumentOutOfRangeException","outputLength"));} length
    } else {
        let length=capacity(vm,&args[2])?;
        if length==0||length>255*hash {return Err(argument(vm,"System.ArgumentException","output"));} length
    };
    let derive=array_derive||span_derive;
    let salt=if derive {if arrays {optional_array(vm,&args[3],"salt")?} else {span(vm,&args[3])?}} else {Vec::new()};
    let info_index=if derive {4} else {3};
    let info=if arrays {optional_array(vm,&args[info_index],"info")?} else {span(vm,&args[info_index])?};
    let prk=if derive {extract(vm,algorithm,&key,&salt)?} else {key};
    let result=expand(vm,algorithm,&prk,&info,length)?;
    if arrays {Ok(Some(bytes(vm,&result)?))} else {write_span(vm,&args[2],&result)?;Ok(None)}
}

pub(super) fn call(vm: &mut Runtime,e: &ExternalMethod,args: &[Value],p: &[String],ret: &str,family: &str) -> VmResult<Option<Value>> {
    if family==HKDF {
        if e.signature.has_this {return Err(unsupported(e));}
        return hkdf(vm,e,args,p,ret);
    }
    if !e.signature.has_this {
        if family==RFC2898&&e.name=="Pbkdf2" {return static_pbkdf(vm,e,args,p,ret);}
        return Err(unsupported(e));
    }
    let owner=vm.base_type_name(&e.owner)?;
    if owner=="System.IDisposable" && !(e.name=="Dispose"&&p.is_empty()&&ret==VOID) {
        return Err(unsupported(e));
    }
    if family==DERIVE_BYTES&&!matches!(e.name.as_str(),".ctor"|"Dispose"|"GetBytes"|"Reset") {
        return Err(unsupported(e));
    }
    if e.name==".ctor"&&ret==VOID {
        if family==DERIVE_BYTES&&p.is_empty() {return Ok(None)}
        if family==RFC2898 {return constructor(vm,e,args,p);}
        return Err(unsupported(e));
    }
    let receiver=&args[0];
    if e.name=="Dispose"&&ret==VOID {
        if p.is_empty() {return public_dispose(vm,receiver)}
        if p==[BOOL] {
            if family==RFC2898&&args[1].as_i32()?!=0 {dispose(vm,receiver)?;}
            return Ok(None);
        }
        return Err(unsupported(e));
    }
    match (e.name.as_str(),p,ret) {
        ("GetBytes",[count],BYTE_ARRAY) if count==INT=>get_bytes(vm,receiver,args[1].as_i32()?),
        ("Reset",[],VOID)=>{reset(vm,receiver,&[])?;Ok(None)},
        ("get_IterationCount",[],INT)=>Ok(Some(get(vm,receiver,ITERATIONS)?)),
        ("set_IterationCount",[value],VOID) if value==INT=>{
            let iterations=positive(vm,args[1].as_i32()?,"value")?;
            reset(vm,receiver,&[(ITERATIONS,Value::I32(iterations as i32))])?;Ok(None)
        },
        ("get_Salt",[],BYTE_ARRAY)=>{let salt=vm.io_bytes(&get(vm,receiver,SALT)?)?;Ok(Some(bytes(vm,&salt)?))},
        ("set_Salt",[value],VOID) if value==BYTE_ARRAY=>{
            let salt=array(vm,&args[1],"value")?;salt_length(salt.len())?;
            let salt=bytes(vm,&salt)?;reset(vm,receiver,&[(SALT,salt)])?;Ok(None)
        },
        ("get_HashAlgorithm",[],ALGORITHM_NAME)=>{
            let algorithm=instance_algorithm(vm,receiver)?;Ok(Some(algorithm_value(vm,algorithm.name())?))
        },
        ("CryptDeriveKey",[a,b,c,d],BYTE_ARRAY) if a==STRING&&b==STRING&&c==INT&&d==BYTE_ARRAY=>
            Err(managed("System.PlatformNotSupportedException","Operation is not supported on this platform.").into()),
        _=>Err(unsupported(e)),
    }
}

#[cfg(test)]
#[path = "kdf_tests.rs"]
mod tests;
