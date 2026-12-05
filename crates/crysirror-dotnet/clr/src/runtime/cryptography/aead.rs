//! Managed AES-GCM, AES-CCM and ChaCha20-Poly1305 contracts.
//! Keys live in the traced heap. No native provider handle is retained.
use super::*;
use super::aead_primitives::{self as primitive, Failure, Mode, Secret};

const GCM: &str = "System.Security.Cryptography.AesGcm";
const CCM: &str = "System.Security.Cryptography.AesCcm";
const CHACHA: &str = "System.Security.Cryptography.ChaCha20Poly1305";
const SIZES: &str = "System.Security.Cryptography.KeySizes";
const A_KEY: u32 = 0xfcc6_3001;
const A_TAG: u32 = 0xfcc6_3002;
const A_DISPOSED: u32 = 0xfcc6_3003;

#[cfg(test)]
#[path = "aead_resource_tests.rs"]
mod resource_tests;

pub(super) fn handles(name: &str) -> bool { matches!(name, GCM | CCM | CHACHA) }
pub(super) fn field_owner(token: u32) -> Option<&'static str> {
    (0xfcc6_3000..0xfcc6_3100).contains(&token).then_some(GCM)
}
fn mode(family: &str) -> Mode { match family { GCM => Mode::Gcm, CCM => Mode::Ccm, _ => Mode::ChaCha } }
fn argument_error(vm: &mut Runtime, message: &str, parameter: Option<&str>) -> Trap {
    vm.reflection_instantiation_error("System.ArgumentException", message, parameter)
}
fn length(vm: &mut Runtime, value: &Value, array: bool, parameter: &str, optional: bool) -> VmResult<usize> {
    if array {
        if matches!(vm.deref(value)?, Value::Null) {
            return if optional { Ok(0) } else { Err(argument(vm, "System.ArgumentNullException", parameter)) };
        }
        let value = vm.deref(value)?;
        match vm.heap.get(value.as_object()?)? {
            ObjectData::Array { element_type, lengths, lower_bounds, elements }
                if *element_type == TypeHandle::builtin(5) && lengths.len() == 1 && lower_bounds == &[0] => Ok(elements.len()),
            _ => Err(invalid("AEAD requires a byte vector").into()),
        }
    } else { vm.span_validate(value)?; capacity(vm, value).map_err(Into::into) }
}
fn read(vm: &mut Runtime, value: &Value, array_input: bool) -> VmResult<Secret> {
    if array_input && matches!(vm.deref(value)?, Value::Null) { return Ok(Secret(Vec::new())); }
    if array_input {
        let value = vm.deref(value)?;
        let ObjectData::Array { elements, .. } = vm.heap.get(value.as_object()?)? else { return Err(invalid("AEAD byte vector").into()); };
        let mut data = Vec::new();
        data.try_reserve_exact(elements.len()).map_err(|e| Error::ResourceLimit(e.to_string()))?;
        for value in elements.iter() { data.push(value.as_i32()? as u8); }
        Ok(Secret(data))
    } else {
        let count = capacity(vm, value)?;
        let mut data = Vec::new();
        data.try_reserve_exact(count).map_err(|e| Error::ResourceLimit(e.to_string()))?;
        for i in 0..count {
            let reference = vm.span_element_address(value, i as i32)?;
            data.push(vm.read_byref(&reference)?.as_i32()? as u8);
        }
        Ok(Secret(data))
    }
}
fn write(vm: &mut Runtime, value: &Value, array_output: bool, data: &[u8]) -> Result<()> {
    if array_output { vm.io_write_array(vm.deref(value)?.as_object()?, 0, data) }
    else {
        for (i, chunk) in data.chunks(128).enumerate() {
            let values: Vec<_> = chunk.iter().map(|b| Value::I32(i32::from(*b))).collect();
            vm.span_write_values(value, i * 128, &values)?;
        }
        Ok(())
    }
}
fn clear(vm: &mut Runtime, value: &Value, array_output: bool, count: usize) -> Result<()> {
    if array_output {
        let object = vm.deref(value)?.as_object()?;
        let ObjectData::Array { elements, .. } = vm.heap.get_mut(object)? else { return Err(invalid("AEAD byte vector")); };
        elements.fill(0, elements.len(), &Value::I32(0))?;
    } else {
        // Clear in bounded chunks; authentication failure must not allocate an
        // extra full-size buffer or publish any unauthenticated plaintext.
        let zeros = vec![Value::I32(0); count.min(128)];
        for start in (0..count).step_by(128) { vm.span_write_values(value, start, &zeros[..(count - start).min(128)])?; }
    }
    Ok(())
}
fn key_sizes(vm: &mut Runtime, family: &str, tag: bool) -> Result<Value> {
    let token = 0xfcc6_3040 + (if family == GCM { 0 } else { 2 }) + u32::from(tag);
    let key = FieldHandle::new(usize::MAX, token, vm.builtin_type(family));
    if let Some(value) = vm.statics.get(&key) { return Ok(value.clone()); }
    let (min, max, skip) = match (family, tag) {
        (GCM, false) => (12, 12, 1), (GCM, true) => (12, 16, 1),
        (_, false) => (7, 13, 1), (_, true) => (4, 16, 2),
    };
    let value = new(vm, SIZES, &[(0xfcc6_1020, Value::I32(min)), (0xfcc6_1021, Value::I32(max)), (0xfcc6_1022, Value::I32(skip))])?;
    vm.statics.insert(key, value.clone());
    Ok(value)
}

pub(super) fn call(vm: &mut Runtime, e: &ExternalMethod, args: &[Value], p: &[String], ret: &str, family: &str) -> VmResult<Option<Value>> {
    if !e.signature.has_this {
        if e.name == "get_IsSupported" && p.is_empty() && ret == BOOL { return Ok(Some(Value::I32(1))); }
        if family != CHACHA && p.is_empty() && ret == SIZES && matches!(e.name.as_str(), "get_NonceByteSizes" | "get_TagByteSizes") {
            return Ok(Some(key_sizes(vm, family, e.name == "get_TagByteSizes")?));
        }
        return Err(unsupported(e));
    }
    let receiver = &args[0];
    if e.name == ".ctor" && ret == VOID && (p == [BYTE_ARRAY] || p == [READ_SPAN] || family == GCM && (p == [BYTE_ARRAY, INT] || p == [READ_SPAN, INT])) {
        let array_input = p[0] == BYTE_ARRAY;
        let key_length = length(vm, &args[1], array_input, "key", false)?;
        if !(if family == CHACHA { key_length == 32 } else { matches!(key_length, 16 | 24 | 32) }) {
            return Err(crypto_error("Specified key is not a valid size for this algorithm."));
        }
        let tag = if p.len() == 2 {
            let tag = args[2].as_i32()?;
            if !(12..=16).contains(&tag) { return Err(argument_error(vm, "The specified tag size is not valid for this algorithm.", Some("tagSizeInBytes"))); }
            tag
        } else { 0 };
        work(vm, key_length)?;
        let key = read(vm, &args[1], array_input)?;
        let stored = bytes(vm, &key.0)?;
        put(vm, receiver, &[(A_KEY, stored), (A_TAG, Value::I32(tag)), (A_DISPOSED, Value::I32(0))])?;
        return Ok(None);
    }
    if e.name == "Dispose" && p.is_empty() && ret == VOID {
        let key = get(vm, receiver, A_KEY)?;
        if !matches!(key, Value::Null) {
            let n = length(vm, &key, true, "key", false)?;
            clear(vm, &key, true, n)?;
        }
        put(vm, receiver, &[(A_KEY, Value::Null), (A_DISPOSED, Value::I32(1))])?;
        return Ok(None);
    }
    if family == GCM && e.name == "get_TagSizeInBytes" && p.is_empty() && ret == "System.Nullable`1[System.Int32]" {
        let tag = number(vm, receiver, A_TAG)?;
        let mut ty = vm.builtin_type("System.Nullable`1"); ty.generic_args.push(TypeHandle::builtin(8));
        return Ok(Some(vm.nullable_value(&ty, (tag != 0).then_some(Value::I32(tag)))?));
    }
    if ret != VOID || !matches!(e.name.as_str(), "Encrypt" | "Decrypt") { return Err(unsupported(e)); }
    let encrypt = e.name == "Encrypt";
    let array_input = p == [BYTE_ARRAY, BYTE_ARRAY, BYTE_ARRAY, BYTE_ARRAY, BYTE_ARRAY];
    let span_input = if encrypt { p == [READ_SPAN, READ_SPAN, SPAN, SPAN, READ_SPAN] }
        else { p == [READ_SPAN, READ_SPAN, READ_SPAN, SPAN, READ_SPAN] };
    if !(array_input || span_input) { return Err(unsupported(e)); }
    let output_index = if encrypt { 3 } else { 4 };
    let tag_index = if encrypt { 4 } else { 3 };
    // Array overloads check every mandatory null argument before inspecting
    // dimensions. Associated data may be null, meaning an empty span.
    let nonce_length = length(vm, &args[1], array_input, "nonce", false)?;
    let input_length = length(vm, &args[2], array_input, if encrypt { "plaintext" } else { "ciphertext" }, false)?;
    let output_length;
    let tag_length;
    if encrypt {
        output_length = length(vm, &args[output_index], array_input, "ciphertext", false)?;
        tag_length = length(vm, &args[tag_index], array_input, "tag", false)?;
    } else {
        tag_length = length(vm, &args[tag_index], array_input, "tag", false)?;
        output_length = length(vm, &args[output_index], array_input, "plaintext", false)?;
    }
    let aad_length = length(vm, &args[5], array_input, "associatedData", true)?;
    if input_length != output_length { return Err(argument_error(vm, "Plaintext and ciphertext must have the same length.", None)); }
    if !(if family == CCM { (7..=13).contains(&nonce_length) } else { nonce_length == 12 }) {
        return Err(argument_error(vm, "The specified nonce is not a valid size for this algorithm.", Some("nonce")));
    }
    let expected_tag = number(vm, receiver, A_TAG)?;
    let tag_valid = match family {
        GCM => (12..=16).contains(&tag_length) && (expected_tag == 0 || expected_tag as usize == tag_length),
        CCM => matches!(tag_length, 4 | 6 | 8 | 10 | 12 | 14 | 16),
        _ => tag_length == 16,
    };
    if !tag_valid { return Err(argument_error(vm, "The specified tag is not a valid size for this algorithm.", Some("tag"))); }
    if number(vm, receiver, A_DISPOSED)? != 0 { return Err(disposed()); }
    let stored = get(vm, receiver, A_KEY)?;
    let key_length = length(vm, &stored, true, "key", false)?;
    if !primitive::valid_lengths(mode(family), key_length, nonce_length, input_length, aad_length, tag_length) {
        return Err(crypto_error("The message is too long for the selected nonce."));
    }
    // Charge the entire operation before allocating host scratch or changing
    // either destination. The factor covers two AES passes plus field/MAC work.
    let work_bytes = input_length.checked_mul(2).and_then(|n| n.checked_add(aad_length))
        .and_then(|n| n.checked_add(64)).and_then(|n| n.checked_mul(512))
        .ok_or_else(|| Error::ResourceLimit("AEAD work overflow".into()))?;
    work(vm, work_bytes)?;
    let key = read(vm, &stored, true)?;
    let nonce = read(vm, &args[1], array_input)?;
    let input_data = read(vm, &args[2], array_input)?;
    let aad = read(vm, &args[5], array_input)?;
    if encrypt {
        let (output, tag) = primitive::encrypt(mode(family), &key.0, &nonce.0, &input_data.0, &aad.0, tag_length)
            .map_err(|failure| match failure {
                Failure::Allocation => Error::ResourceLimit("AEAD scratch allocation".into()).into(),
                _ => crypto_error("Authenticated encryption failed."),
            })?;
        write(vm, &args[output_index], array_input, &output.0)?;
        write(vm, &args[tag_index], array_input, &tag)?;
    } else {
        let tag = read(vm, &args[tag_index], array_input)?;
        match primitive::decrypt(mode(family), &key.0, &nonce.0, &input_data.0, &aad.0, &tag.0) {
            Ok(output) => write(vm, &args[output_index], array_input, &output.0)?,
            Err(Failure::Authentication) => {
                clear(vm, &args[output_index], array_input, output_length)?;
                return Err(managed("System.Security.Cryptography.AuthenticationTagMismatchException", "The computed authentication tag did not match the input authentication tag.").into());
            }
            Err(Failure::Length) => return Err(crypto_error("Authenticated decryption failed.")),
            Err(Failure::Allocation) => return Err(Error::ResourceLimit("AEAD scratch allocation".into()).into()),
        }
    }
    Ok(None)
}
