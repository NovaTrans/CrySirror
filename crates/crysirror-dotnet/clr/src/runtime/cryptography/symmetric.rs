//! AES managed contracts and reusable ICryptoTransform state. All persistent
//! key/IV/buffer state is ordinary managed data, traced by the existing GC.
use super::*;
mod custom;
pub(super) const SYM: &str = "System.Security.Cryptography.SymmetricAlgorithm";
const AES: &str = "System.Security.Cryptography.Aes";
const IMPL: &str = "System.Security.Cryptography.AesImplementation";
const SIZES: &str = "System.Security.Cryptography.KeySizes";
const TRANSFORM: &str = "System.Security.Cryptography.ICryptoTransform";
const ENC: &str = "System.Security.Cryptography.UniversalCryptoEncryptor";
const DEC: &str = "System.Security.Cryptography.UniversalCryptoDecryptor";
const MODE_TYPE: &str = "System.Security.Cryptography.CipherMode";
const PAD_TYPE: &str = "System.Security.Cryptography.PaddingMode";
const SIZES_ARRAY: &str = "System.Security.Cryptography.KeySizes[]";
pub(super) const S_KEY: u32 = 0xfcc6_1001;
pub(super) const S_IV: u32 = 0xfcc6_1002;
pub(super) const S_MODE: u32 = 0xfcc6_1003;
pub(super) const S_PADDING: u32 = 0xfcc6_1004;
pub(super) const S_KEY_SIZE: u32 = 0xfcc6_1005;
pub(super) const S_BLOCK_SIZE: u32 = 0xfcc6_1006;
pub(super) const S_FEEDBACK: u32 = 0xfcc6_1007;
pub(super) const S_LEGAL_KEYS: u32 = 0xfcc6_1008;
pub(super) const S_LEGAL_BLOCKS: u32 = 0xfcc6_1009;
const S_CHAIN: u32 = 0xfcc6_1010;
const S_HELD: u32 = 0xfcc6_1011;
const S_ENCRYPT: u32 = 0xfcc6_1012;
const S_DISPOSED: u32 = 0xfcc6_1013;
const K_MIN: u32 = 0xfcc6_1020;
const K_MAX: u32 = 0xfcc6_1021;
const K_SKIP: u32 = 0xfcc6_1022;

pub(super) fn handles(n: &str) -> bool {
    matches!(
        n,
        SYM | AES
            | IMPL
            | SIZES
            | ENC
            | DEC
            | "System.Security.Cryptography.UniversalCryptoTransform"
            | "System.Security.Cryptography.AesManaged"
            | "System.Security.Cryptography.AesCryptoServiceProvider"
    )
}
pub(super) fn transform(n: &str) -> bool {
    matches!(
        n,
        ENC | DEC | "System.Security.Cryptography.UniversalCryptoTransform"
    )
}
pub(super) fn field_owner(token: u32) -> Option<&'static str> {
    if (0xfcc6_1000..0xfcc6_1020).contains(&token) {
        Some(SYM)
    } else if (0xfcc6_1020..0xfcc6_1030).contains(&token) {
        Some(SIZES)
    } else {
        None
    }
}
fn int(v: i32) -> Value {
    Value::I32(v)
}
fn key_size(n: i32) -> bool {
    matches!(n, 128 | 192 | 256)
}
fn pad_check(vm: &mut Runtime, padding: i32) -> VmResult<()> {
    if !(1..=5).contains(&padding) {
        Err(argument(
            vm,
            "System.ArgumentOutOfRangeException",
            "paddingMode",
        ))
    } else {
        Ok(())
    }
}
fn feedback_check(vm: &mut Runtime, feedback: i32, block: i32) -> VmResult<()> {
    if feedback <= 0 || feedback > block || feedback % 8 != 0 {
        Err(argument(
            vm,
            "System.ArgumentException",
            "feedbackSizeInBits",
        ))
    } else {
        Ok(())
    }
}
fn lengths(vm: &mut Runtime, length: i32, padding: i32, block: i32, cfb: bool) -> VmResult<i32> {
    if length < 0 {
        return Err(argument(
            vm,
            "System.ArgumentOutOfRangeException",
            "plaintextLength",
        ));
    }
    if cfb {
        if block <= 0 {
            return Err(argument(
                vm,
                "System.ArgumentOutOfRangeException",
                "feedbackSizeInBits",
            ));
        }
        if block % 8 != 0 {
            return Err(argument(
                vm,
                "System.ArgumentException",
                "feedbackSizeInBits",
            ));
        }
    } else if block <= 0 || block % 8 != 0 {
        return Err(managed(
            "System.InvalidOperationException",
            "Unsupported block size.",
        )
        .into());
    }
    let size = block / 8;
    let rem = length % size;
    let result = match padding {
        1 => {
            if rem != 0 {
                return Err(argument(vm, "System.ArgumentException", "plaintextLength"));
            }
            Some(length)
        }
        3 if rem == 0 => Some(length),
        2..=5 => length.checked_sub(rem).and_then(|n| n.checked_add(size)),
        _ => {
            return Err(argument(
                vm,
                "System.ArgumentOutOfRangeException",
                "paddingMode",
            ))
        }
    };
    result.ok_or_else(|| argument(vm, "System.ArgumentOutOfRangeException", "plaintextLength"))
}
fn init(vm: &mut Runtime, receiver: &Value, aes: bool) -> VmResult<()> {
    let mut fields = vec![(S_MODE, int(1)), (S_PADDING, int(2))];
    if aes {
        let key = new(
            vm,
            SIZES,
            &[(K_MIN, int(128)), (K_MAX, int(256)), (K_SKIP, int(64))],
        )?;
        let block = new(
            vm,
            SIZES,
            &[(K_MIN, int(128)), (K_MAX, int(128)), (K_SKIP, int(0))],
        )?;
        let ty = vm.builtin_type(SIZES);
        let keys = Value::Object(vm.make_array(ty.clone(), vec![key])?);
        vm.transient_roots.push(keys.clone());
        let blocks = Value::Object(vm.make_array(ty, vec![block])?);
        vm.transient_roots.push(blocks.clone());
        fields.extend([
            (S_KEY_SIZE, int(256)),
            (S_BLOCK_SIZE, int(128)),
            (S_FEEDBACK, int(8)),
            (S_LEGAL_KEYS, keys),
            (S_LEGAL_BLOCKS, blocks),
        ]);
    }
    put(vm, receiver, &fields)?;
    Ok(())
}
fn clone_array(vm: &mut Runtime, value: &Value) -> VmResult<Value> {
    let object = value.as_object()?;
    let ObjectData::Array {
        element_type,
        elements,
        ..
    } = vm.heap.get(object)?
    else {
        return Err(invalid("symmetric array expected").into());
    };
    let ty = element_type.clone();
    let elements = elements.to_vec();
    let result = Value::Object(vm.make_array(ty, elements.to_vec())?);
    vm.transient_roots.push(result.clone());
    Ok(result)
}
fn read_bytes(vm: &mut Runtime, receiver: &Value, token: u32) -> VmResult<Vec<u8>> {
    let old = get(vm, receiver, token)?;
    if !matches!(old, Value::Null) {
        return Ok(vm.io_bytes(&old)?);
    }
    let count = number(
        vm,
        receiver,
        if token == S_KEY {
            S_KEY_SIZE
        } else {
            S_BLOCK_SIZE
        },
    )? / 8;
    if count < 0 {
        return Err(crypto_error("Invalid symmetric size."));
    }
    let data = random::entropy(vm, count as usize)?;
    let value = bytes(vm, &data)?;
    put(vm, receiver, &[(token, value)])?;
    Ok(data)
}
fn clear_buffer(vm: &mut Runtime, value: &Value) -> Result<()> {
    if let Value::Object(o) = value {
        let n = vm.io_bytes(value)?.len();
        vm.io_write_array(*o, 0, &vec![0; n])?;
    }
    Ok(())
}
fn clear(vm: &mut Runtime, receiver: &Value) -> VmResult<()> {
    for token in [S_KEY, S_IV] {
        let value = get(vm, receiver, token)?;
        clear_buffer(vm, &value)?;
    }
    put(vm, receiver, &[(S_KEY, Value::Null), (S_IV, Value::Null)])?;
    Ok(())
}
fn valid(vm: &mut Runtime, receiver: &Value, n: i32, token: u32) -> VmResult<(bool, bool)> {
    let sizes = get(vm, receiver, token)?;
    let object = sizes.as_object()?;
    let ObjectData::Array { elements, .. } = vm.heap.get(object)? else {
        return Err(invalid("legal key sizes array expected").into());
    };
    let elements = elements.to_vec();
    for row in elements {
        let min = number(vm, &row, K_MIN)?;
        let max = number(vm, &row, K_MAX)?;
        let skip = number(vm, &row, K_SKIP)?;
        if skip == 0 && n == min {
            return Ok((true, true));
        }
        if skip > 0
            && n >= min
            && n <= max
            && (i64::from(n) - i64::from(min)) % i64::from(skip) == 0
        {
            return Ok((true, false));
        }
    }
    Ok((false, false))
}
fn make_transform(
    vm: &mut Runtime,
    receiver: &Value,
    key: Vec<u8>,
    iv: Option<Vec<u8>>,
    encrypt: bool,
) -> VmResult<Value> {
    if !key_size((key.len() as i64 * 8).try_into().unwrap_or(-1)) {
        return Err(argument(vm, "System.ArgumentException", "rgbKey"));
    }
    let block = number(vm, receiver, S_BLOCK_SIZE)?;
    if iv
        .as_ref()
        .is_some_and(|v| v.len() as i64 * 8 != i64::from(block))
    {
        return Err(argument(vm, "System.ArgumentException", "rgbIV"));
    }
    let mode = number(vm, receiver, S_MODE)?;
    let feedback = number(vm, receiver, S_FEEDBACK)?;
    if mode == 4 && !matches!(feedback, 8 | 128) {
        return Err(crypto_error(
            "The specified feedback size is not supported.",
        ));
    }
    if !matches!(mode, 1 | 2 | 4) {
        return Err(managed(
            "System.NotSupportedException",
            "Specified cipher mode is not supported.",
        )
        .into());
    }
    let iv = if mode == 2 {
        vec![0; 16]
    } else {
        match iv {
            Some(iv) => iv,
            None => {
                return Err(crypto_error(
                    "The cipher mode requires an initialization vector.",
                ))
            }
        }
    };
    let key = bytes(vm, &key)?;
    let iv = bytes(vm, &iv)?;
    new(
        vm,
        if encrypt { ENC } else { DEC },
        &[
            (S_KEY, key),
            (S_IV, iv.clone()),
            (S_CHAIN, iv),
            (S_MODE, int(mode)),
            (S_PADDING, int(number(vm, receiver, S_PADDING)?)),
            (S_FEEDBACK, int(feedback)),
            (S_ENCRYPT, int(i32::from(encrypt))),
        ],
    )
    .map_err(Trap::from)
}
fn cipher(
    vm: &mut Runtime,
    key: &[u8],
    chain: &mut [u8; 16],
    mode: i32,
    feedback: i32,
    encrypt: bool,
    data: &[u8],
) -> VmResult<Vec<u8>> {
    let unit = if mode == 4 { feedback as usize / 8 } else { 16 };
    if unit == 0 || data.len() % unit != 0 {
        return Err(crypto_error("The input data is not a complete block."));
    }
    work(
        vm,
        data.len()
            .checked_mul(if mode == 4 && feedback == 8 { 160 } else { 10 })
            .ok_or_else(|| Error::ResourceLimit("AES work overflow".into()))?,
    )?;
    vm.heap.check_array_allocation(data.len(), 1, &int(0))?;
    let aes = aes::Aes::new(key).ok_or_else(|| crypto_error("Invalid key size."))?;
    let mut out = Vec::new();
    out.try_reserve_exact(data.len())
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    for input in data.chunks_exact(unit) {
        if mode == 4 {
            let mask = aes.encrypt(*chain);
            let result: Vec<u8> = input.iter().zip(mask).map(|(a, b)| a ^ b).collect();
            chain.copy_within(unit.., 0);
            chain[16 - unit..].copy_from_slice(if encrypt { &result } else { input });
            out.extend(result);
        } else {
            let mut b = [0; 16];
            b.copy_from_slice(input);
            if encrypt {
                if mode == 1 {
                    for (j, v) in b.iter_mut().enumerate() {
                        *v ^= chain[j];
                    }
                }
                b = aes.encrypt(b);
                if mode == 1 {
                    *chain = b;
                }
            } else {
                b = aes.decrypt(b);
                if mode == 1 {
                    for (j, v) in b.iter_mut().enumerate() {
                        *v ^= chain[j];
                    }
                    chain.copy_from_slice(input);
                }
            }
            out.extend_from_slice(&b);
        }
    }
    Ok(out)
}
fn padded(vm: &mut Runtime, data: &[u8], unit: usize, padding: i32) -> VmResult<Vec<u8>> {
    let extra = match padding {
        1 => {
            if data.len() % unit != 0 {
                return Err(crypto_error("The input data is not a complete block."));
            }
            0
        }
        3 => (unit - data.len() % unit) % unit,
        2 | 4 | 5 => unit - data.len() % unit,
        _ => return Err(crypto_error("Unknown padding mode.")),
    };
    let len = data
        .len()
        .checked_add(extra)
        .ok_or_else(|| Error::ResourceLimit("AES length overflow".into()))?;
    vm.heap.check_array_allocation(len, 1, &int(0))?;
    work(vm, len)?;
    let mut output = Vec::new();
    output
        .try_reserve_exact(len)
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    output.extend_from_slice(data);
    output.resize(len, 0);
    if extra > 0 {
        match padding {
            2 => output[data.len()..].fill(extra as u8),
            4 => output[len - 1] = extra as u8,
            5 => {
                random::fill_os(&mut output[data.len()..len - 1])?;
                output[len - 1] = extra as u8;
            }
            _ => {}
        }
    }
    Ok(output)
}
fn unpad(data: &mut Vec<u8>, padding: i32, unit: usize) -> VmResult<()> {
    if matches!(padding, 1 | 3) || data.is_empty() {
        return Ok(());
    }
    let n = *data.last().unwrap() as usize;
    if n == 0 || n > unit || n > data.len() {
        return Err(crypto_error("Padding is invalid and cannot be removed."));
    }
    let mut different = 0;
    if padding == 2 {
        for b in &data[data.len() - n..] {
            different |= *b ^ (n as u8);
        }
    }
    if padding == 4 {
        for b in &data[data.len() - n..data.len() - 1] {
            different |= *b;
        }
    }
    if different != 0 {
        return Err(crypto_error("Padding is invalid and cannot be removed."));
    }
    data.truncate(data.len() - n);
    Ok(())
}
fn stored(vm: &Runtime, receiver: &Value, token: u32) -> Result<Vec<u8>> {
    let v = get(vm, receiver, token)?;
    if matches!(v, Value::Null) {
        Ok(Vec::new())
    } else {
        vm.io_bytes(&v)
    }
}
fn transform_call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[String],
    ret: &str,
) -> VmResult<Option<Value>> {
    let receiver = &args[0];
    if e.name == "Dispose" && p.is_empty() && ret == VOID {
        for token in [S_KEY, S_CHAIN, S_HELD, S_IV] {
            clear_buffer(vm, &get(vm, receiver, token)?)?;
        }
        put(
            vm,
            receiver,
            &[
                (S_DISPOSED, int(1)),
                (S_KEY, Value::Null),
                (S_CHAIN, Value::Null),
                (S_HELD, Value::Null),
                (S_IV, Value::Null),
            ],
        )?;
        return Ok(None);
    }
    if p.is_empty() {
        match (e.name.as_str(), ret) {
            ("get_CanReuseTransform" | "get_CanTransformMultipleBlocks", BOOL) => {
                return Ok(Some(int(1)))
            }
            ("get_InputBlockSize" | "get_OutputBlockSize", INT) => return Ok(Some(int(16))),
            _ => {}
        }
    }
    let final_block =
        e.name == "TransformFinalBlock" && p == [BYTE_ARRAY, INT, INT] && ret == BYTE_ARRAY;
    if !final_block
        && !(e.name == "TransformBlock"
            && p == [BYTE_ARRAY, INT, INT, BYTE_ARRAY, INT]
            && ret == INT)
    {
        return Err(unsupported(e));
    }
    let input = array(vm, &args[1], "inputBuffer")?;
    let offset = args[2].as_i32()?;
    let count = args[3].as_i32()?;
    if offset < 0 {
        return Err(argument(
            vm,
            "System.ArgumentOutOfRangeException",
            "inputOffset",
        ));
    }
    if final_block && count < 0 {
        return Err(argument(
            vm,
            "System.ArgumentOutOfRangeException",
            "inputCount",
        ));
    }
    if offset as usize > input.len() {
        return Err(argument(
            vm,
            "System.ArgumentOutOfRangeException",
            "inputOffset",
        ));
    }
    if count < 0
        || !final_block && (count == 0 || count % 16 != 0)
        || count as usize > input.len() - offset as usize
    {
        return Err(argument(
            vm,
            "System.ArgumentOutOfRangeException",
            "inputCount",
        ));
    }
    let output = if final_block {
        None
    } else {
        let buf = array(vm, &args[4], "outputBuffer")?;
        let offset = args[5].as_i32()?;
        if offset > buf.len() as i32 || offset >= 0 && count as usize > buf.len() - offset as usize
        {
            return Err(argument(
                vm,
                "System.ArgumentOutOfRangeException",
                "outputOffset",
            ));
        }
        if offset < 0 {
            return Err(argument(vm, "System.ArgumentOutOfRangeException", ""));
        }
        Some((args[4].as_object()?, offset as usize))
    };
    if number(vm, receiver, S_DISPOSED)? != 0 {
        return Err(disposed());
    }
    let input = &input[offset as usize..offset as usize + count as usize];
    let key = stored(vm, receiver, S_KEY)?;
    let mut chain = [0; 16];
    let old = stored(vm, receiver, S_CHAIN)?;
    if old.len() != 16 {
        return Err(invalid("AES chaining state").into());
    }
    chain.copy_from_slice(&old);
    let mode = number(vm, receiver, S_MODE)?;
    let padding = number(vm, receiver, S_PADDING)?;
    let feedback = number(vm, receiver, S_FEEDBACK)?;
    let encrypt = number(vm, receiver, S_ENCRYPT)? != 0;
    let unit = if mode == 4 { feedback as usize / 8 } else { 16 };
    let mut held = stored(vm, receiver, S_HELD)?;
    let result = if final_block {
        if encrypt {
            let input = padded(vm, input, unit, padding)?;
            cipher(vm, &key, &mut chain, mode, feedback, true, &input)?
        } else {
            if input.len() % unit != 0 {
                return Err(crypto_error("The input data is not a complete block."));
            }
            held.extend_from_slice(input);
            let mut data = cipher(vm, &key, &mut chain, mode, feedback, false, &held)?;
            // The underlying cipher resets before padding validation, but the
            // decryptor retains its held block when padding removal throws.
            let initial = get(vm, receiver, S_IV)?;
            put(vm, receiver, &[(S_CHAIN, initial)])?;
            unpad(&mut data, padding, 16)?;
            data
        }
    } else {
        let data = if !encrypt && matches!(padding, 2 | 4 | 5) {
            held.extend_from_slice(input);
            let split = held.len() - 16;
            let output = held[..split].to_vec();
            held = held[split..].to_vec();
            output
        } else {
            held.clear();
            input.to_vec()
        };
        cipher(vm, &key, &mut chain, mode, feedback, encrypt, &data)?
    };
    let value = if final_block {
        Some(bytes(vm, &result)?)
    } else {
        None
    };
    let next_chain = if final_block {
        get(vm, receiver, S_IV)?
    } else {
        bytes(vm, &chain)?
    };
    let next_held = if final_block || held.is_empty() {
        Value::Null
    } else {
        bytes(vm, &held)?
    };
    put(vm, receiver, &[(S_CHAIN, next_chain), (S_HELD, next_held)])?;
    if let Some((object, offset)) = output {
        vm.io_write_array(object, offset, &result)?;
        Ok(Some(int(result.len() as i32)))
    } else {
        Ok(value)
    }
}
fn one_shot(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[String],
    ret: &str,
) -> VmResult<Option<Value>> {
    let name = e.name.as_str();
    let trying = name.starts_with("Try");
    let encrypt = name.contains("Encrypt");
    let mode = if name.ends_with("Ecb") {
        2
    } else if name.ends_with("Cbc") {
        1
    } else {
        4
    };
    let iv = mode != 2;
    let n = 1 + usize::from(iv); // first parameter after input/IV
    let is_array = ret == BYTE_ARRAY;
    let output = if is_array { None } else { Some(n) };
    let outref = if trying {
        Some(if mode == 2 { n + 2 } else { n + 1 })
    } else {
        None
    };
    let pad_index = if is_array {
        n
    } else if trying && mode != 2 {
        n + 2
    } else {
        n + 1
    };
    let feedback_index = pad_index + 1;
    let mut expected = vec![
        if is_array && p.first().map(String::as_str) == Some(BYTE_ARRAY) {
            BYTE_ARRAY
        } else {
            READ_SPAN
        },
    ];
    if iv {
        expected.push(expected[0]);
    }
    if !is_array {
        expected.push(SPAN);
    }
    if trying && mode != 2 {
        expected.push("System.Int32&");
    }
    expected.push(PAD_TYPE);
    if mode == 4 {
        expected.push(INT);
    }
    if trying && mode == 2 {
        expected.push("System.Int32&");
    }
    if p.iter().map(String::as_str).collect::<Vec<_>>() != expected
        || ret
            != if trying {
                BOOL
            } else if is_array {
                BYTE_ARRAY
            } else {
                INT
            }
    {
        return Err(unsupported(e));
    }
    let receiver_type = vm.value_type(&vm.deref(&args[0])?)?;
    if !receiver_type.is_builtin() {
        return custom::one_shot(
            vm, e, args, p, ret, mode, encrypt, trying, n, pad_index, outref,
        );
    }
    let data = input(
        vm,
        &args[1],
        &p[0],
        if encrypt { "plaintext" } else { "ciphertext" },
    )?;
    let ivdata = if iv {
        input(vm, &args[2], &p[1], "iv")?
    } else {
        vec![0; 16]
    };
    let padding = args[pad_index + 1].as_i32()?;
    pad_check(vm, padding)?;
    if ivdata.len() != 16 {
        return Err(argument(vm, "System.ArgumentException", "iv"));
    }
    let feedback = if mode == 4 {
        args[feedback_index + 1].as_i32()?
    } else {
        8
    };
    if mode == 4 {
        feedback_check(vm, feedback, number(vm, &args[0], S_BLOCK_SIZE)?)?;
    }
    if is_array && encrypt {
        lengths(
            vm,
            data.len()
                .try_into()
                .map_err(|_| Error::ResourceLimit("AES input length".into()))?,
            padding,
            if mode == 4 {
                feedback
            } else {
                number(vm, &args[0], S_BLOCK_SIZE)?
            },
            mode == 4,
        )?;
    }
    if actual(vm, &args[0])? != IMPL {
        return Err(managed(
            "System.NotSupportedException",
            "Method not supported. Derived class must override.",
        )
        .into());
    }
    if mode == 4 && !matches!(feedback, 8 | 128) {
        return Err(crypto_error(
            "The specified feedback size is not supported.",
        ));
    }
    let key = read_bytes(vm, &args[0], S_KEY)?;
    let unit = if mode == 4 { feedback as usize / 8 } else { 16 };
    let mut chain = [0; 16];
    chain.copy_from_slice(&ivdata);
    if !encrypt && data.len() % unit != 0 {
        return Err(crypto_error("The input data is not a complete block."));
    }
    let data = if encrypt {
        padded(vm, &data, unit, padding)?
    } else {
        data
    };
    if let Some(index) = output {
        // Encrypt can determine capacity before touching destination or work.
        if encrypt && capacity(vm, &args[index + 1])? < data.len() {
            if let Some(out) = outref {
                let Value::ByRef(r) = &args[out + 1] else {
                    return Err(invalid("AES out requires byref").into());
                };
                vm.write_byref(r, int(0))?;
                return Ok(Some(int(0)));
            }
            return Err(argument(vm, "System.ArgumentException", "destination"));
        }
    }
    if !encrypt {
        if let Some(index) = output {
            let cap = capacity(vm, &args[index + 1])?;
            if cap < data.len() && (matches!(padding, 1 | 3) || data.len().saturating_sub(16) > cap)
            {
                if let Some(out) = outref {
                    let Value::ByRef(r) = &args[out + 1] else {
                        return Err(invalid("AES out requires byref").into());
                    };
                    vm.write_byref(r, int(0))?;
                    return Ok(Some(int(0)));
                }
                return Err(argument(vm, "System.ArgumentException", "destination"));
            }
        }
        if data.is_empty() && matches!(padding, 2 | 4 | 5) {
            return Err(managed(
                "System.IndexOutOfRangeException",
                "Index was outside the bounds of the array.",
            )
            .into());
        }
    }
    let mut result = cipher(vm, &key, &mut chain, mode, feedback, encrypt, &data)?;
    if !encrypt {
        let original = result.len();
        let depad = unpad(&mut result, padding, 16);
        if let Some(index) = output {
            if capacity(vm, &args[index + 1])? >= original {
                let mut written = vec![0; original];
                if depad.is_ok() {
                    written[..result.len()].copy_from_slice(&result);
                }
                write_span(vm, &args[index + 1], &written)?;
            } else if original > 128
                && (depad.is_err() || capacity(vm, &args[index + 1])? < result.len())
            {
                // CoreCLR decrypts large, non-overlapping (or exactly in-place)
                // prefixes directly, then clears that prefix on padding failure.
                vm.memory_view_layout(&TypeHandle::builtin(5))?;
                let a = vm.address_identity(&vm.span_reference(&args[1])?)?;
                let b = vm.address_identity(&vm.span_reference(&args[index + 1])?)?;
                let overlap = a.0 == b.0
                    && a.1 < b.1.saturating_add(capacity(vm, &args[index + 1])? as isize)
                    && b.1 < a.1.saturating_add(original as isize);
                if !overlap || a.1 == b.1 {
                    write_span(vm, &args[index + 1], &vec![0; original - 16])?;
                }
            }
        }
        depad?;
    }
    if let Some(index) = output {
        if capacity(vm, &args[index + 1])? < result.len() {
            if let Some(out) = outref {
                let Value::ByRef(r) = &args[out + 1] else {
                    return Err(invalid("AES out requires byref").into());
                };
                vm.write_byref(r, int(0))?;
                return Ok(Some(int(0)));
            }
            return Err(argument(vm, "System.ArgumentException", "destination"));
        }
        write_span(vm, &args[index + 1], &result)?;
        if let Some(out) = outref {
            let Value::ByRef(r) = &args[out + 1] else {
                return Err(invalid("AES out requires byref").into());
            };
            vm.write_byref(r, int(result.len() as i32))?;
            Ok(Some(int(1)))
        } else {
            Ok(Some(int(result.len() as i32)))
        }
    } else {
        Ok(Some(bytes(vm, &result)?))
    }
}
pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[String],
    ret: &str,
    family: &str,
) -> VmResult<Option<Value>> {
    if family == SIZES {
        if e.signature.has_this && e.name == ".ctor" && p == [INT, INT, INT] && ret == VOID {
            put(
                vm,
                &args[0],
                &[
                    (K_MIN, args[1].clone()),
                    (K_MAX, args[2].clone()),
                    (K_SKIP, args[3].clone()),
                ],
            )?;
            return Ok(None);
        }
        if e.signature.has_this && p.is_empty() && ret == INT {
            let token = match e.name.as_str() {
                "get_MinSize" => K_MIN,
                "get_MaxSize" => K_MAX,
                "get_SkipSize" => K_SKIP,
                _ => return Err(unsupported(e)),
            };
            return Ok(Some(int(number(vm, &args[0], token)?)));
        }
        return Err(unsupported(e));
    }
    if transform(family) {
        return transform_call(vm, e, args, p, ret);
    }
    if !e.signature.has_this {
        if e.name == "Create" && p.is_empty() && ret == AES {
            let object = new(vm, IMPL, &[])?;
            init(vm, &object, true)?;
            return Ok(Some(object));
        }
        if e.name == "Create" && p.is_empty() && ret == SYM {
            return Err(managed(
                "System.PlatformNotSupportedException",
                "Default algorithm selection is not supported.",
            )
            .into());
        }
        if e.name == "Create" && p == [STRING] && matches!(ret, AES | SYM) {
            if matches!(args[0], Value::Null) {
                return Err(argument(vm, "System.ArgumentNullException", "name"));
            }
            let name = vm.get_string(args[0].as_object()?)?;
            let actual = match name.to_ascii_lowercase().as_str() {
                "aes"
                | "system.security.cryptography.aes"
                | "system.security.cryptography.aescryptoserviceprovider" => {
                    "System.Security.Cryptography.AesCryptoServiceProvider"
                }
                "system.security.cryptography.aesmanaged" => {
                    "System.Security.Cryptography.AesManaged"
                }
                _ => return Ok(Some(Value::Null)),
            };
            let object = new(vm, actual, &[])?;
            init(vm, &object, true)?;
            return Ok(Some(object));
        }
        return Err(unsupported(e));
    }
    let receiver = &args[0];
    if e.name == ".ctor" && p.is_empty() && ret == VOID {
        init(vm, receiver, family != SYM)?;
        return Ok(None);
    }
    if matches!(e.name.as_str(), "Dispose" | "Clear") && ret == VOID {
        if p.is_empty() {
            virtual_call(
                vm,
                receiver,
                SYM,
                "Dispose",
                vec![TypeSig::Bool],
                TypeSig::Void,
                &[int(1)],
            )?;
            suppress_finalize(vm, receiver)?;
            return Ok(None);
        }
        if e.name == "Dispose" && p == [BOOL] {
            if args[1].as_i32()? != 0 {
                clear(vm, receiver)?;
            }
            return Ok(None);
        }
    }
    if p.is_empty() {
        let token = match e.name.as_str() {
            "get_BlockSize" => Some(S_BLOCK_SIZE),
            "get_FeedbackSize" => Some(S_FEEDBACK),
            "get_KeySize" => Some(S_KEY_SIZE),
            "get_Mode" => Some(S_MODE),
            "get_Padding" => Some(S_PADDING),
            _ => None,
        };
        if let Some(token) = token {
            let expected = if token == S_MODE {
                MODE_TYPE
            } else if token == S_PADDING {
                PAD_TYPE
            } else {
                INT
            };
            if ret == expected {
                return Ok(Some(int(number(vm, receiver, token)?)));
            }
        }
        if ret == BYTE_ARRAY && matches!(e.name.as_str(), "get_Key" | "get_IV") {
            let token = if e.name == "get_Key" { S_KEY } else { S_IV };
            let data = read_bytes(vm, receiver, token)?;
            return Ok(Some(bytes(vm, &data)?));
        }
        if ret == SIZES_ARRAY
            && matches!(e.name.as_str(), "get_LegalKeySizes" | "get_LegalBlockSizes")
        {
            return Ok(Some(clone_array(
                vm,
                &get(
                    vm,
                    receiver,
                    if e.name == "get_LegalKeySizes" {
                        S_LEGAL_KEYS
                    } else {
                        S_LEGAL_BLOCKS
                    },
                )?,
            )?));
        }
        if ret == VOID && matches!(e.name.as_str(), "GenerateKey" | "GenerateIV") {
            let token = if e.name == "GenerateKey" { S_KEY } else { S_IV };
            let n = number(
                vm,
                receiver,
                if token == S_KEY {
                    S_KEY_SIZE
                } else {
                    S_BLOCK_SIZE
                },
            )? / 8;
            if n < 0 {
                return Err(crypto_error("Invalid symmetric size."));
            }
            let data = random::entropy(vm, n as usize)?;
            let value = bytes(vm, &data)?;
            put(vm, receiver, &[(token, value)])?;
            return Ok(None);
        }
    }
    if e.name == "ValidKeySize" && p == [INT] && ret == BOOL {
        return Ok(Some(int(i32::from(
            valid(vm, receiver, args[1].as_i32()?, S_LEGAL_KEYS)?.0,
        ))));
    }
    if ret == VOID && p.len() == 1 {
        let value = args[1].clone();
        if e.name == "set_Key" && p == [BYTE_ARRAY] {
            let data = array(vm, &value, "value")?;
            let bits = (data.len() as i64 * 8).try_into().unwrap_or(-1);
            if !valid(vm, receiver, bits, S_LEGAL_KEYS)?.0 {
                return Err(crypto_error(
                    "Specified key is not a valid size for this algorithm.",
                ));
            }
            let key = bytes(vm, &data)?;
            put(vm, receiver, &[(S_KEY_SIZE, int(bits)), (S_KEY, key)])?;
            return Ok(None);
        }
        if e.name == "set_IV" && p == [BYTE_ARRAY] {
            let data = array(vm, &value, "value")?;
            if data.len() as i64 * 8 != i64::from(number(vm, receiver, S_BLOCK_SIZE)?) {
                return Err(crypto_error(
                    "Specified initialization vector does not match the block size.",
                ));
            }
            let value = bytes(vm, &data)?;
            put(vm, receiver, &[(S_IV, value)])?;
            return Ok(None);
        }
        if (matches!(
            e.name.as_str(),
            "set_KeySize" | "set_BlockSize" | "set_FeedbackSize"
        ) && p == [INT])
            || e.name == "set_Mode" && p == [MODE_TYPE]
            || e.name == "set_Padding" && p == [PAD_TYPE]
        {
            let n = value.as_i32()?;
            let token = match e.name.as_str() {
                "set_KeySize" => {
                    if !valid(vm, receiver, n, S_LEGAL_KEYS)?.0 {
                        return Err(crypto_error("Invalid key size."));
                    }
                    put(vm, receiver, &[(S_KEY, Value::Null)])?;
                    S_KEY_SIZE
                }
                "set_BlockSize" => {
                    let (ok, zero) = valid(vm, receiver, n, S_LEGAL_BLOCKS)?;
                    if !ok {
                        return Err(crypto_error("Invalid block size."));
                    }
                    if zero || n != number(vm, receiver, S_BLOCK_SIZE)? {
                        put(vm, receiver, &[(S_IV, Value::Null)])?;
                    }
                    S_BLOCK_SIZE
                }
                "set_FeedbackSize" => {
                    if n <= 0 || n > number(vm, receiver, S_BLOCK_SIZE)? || n % 8 != 0 {
                        return Err(crypto_error("Invalid feedback size."));
                    }
                    S_FEEDBACK
                }
                "set_Mode" => {
                    if !matches!(n, 1 | 2 | 4) {
                        return Err(crypto_error("Invalid cipher mode."));
                    }
                    S_MODE
                }
                "set_Padding" => {
                    if !(1..=5).contains(&n) {
                        return Err(crypto_error("Invalid padding mode."));
                    }
                    S_PADDING
                }
                _ => unreachable!(),
            };
            put(vm, receiver, &[(token, int(n))])?;
            return Ok(None);
        }
    }
    if matches!(e.name.as_str(), "CreateEncryptor" | "CreateDecryptor") && ret == TRANSFORM {
        let (key, iv) = if p.is_empty() {
            (
                read_bytes(vm, receiver, S_KEY)?,
                Some(read_bytes(vm, receiver, S_IV)?),
            )
        } else if p == [BYTE_ARRAY, BYTE_ARRAY] {
            (
                array(vm, &args[1], "rgbKey")?,
                if matches!(args[2], Value::Null) {
                    None
                } else {
                    Some(array(vm, &args[2], "rgbIV")?)
                },
            )
        } else {
            return Err(unsupported(e));
        };
        return Ok(Some(make_transform(
            vm,
            receiver,
            key,
            iv,
            e.name == "CreateEncryptor",
        )?));
    }
    if ret == INT
        && matches!(
            e.name.as_str(),
            "GetCiphertextLengthEcb" | "GetCiphertextLengthCbc" | "GetCiphertextLengthCfb"
        )
    {
        let cfb = e.name.ends_with("Cfb");
        if (!cfb && p != [INT, PAD_TYPE]) || (cfb && p != [INT, PAD_TYPE, INT]) {
            return Err(unsupported(e));
        }
        let input_length = args[1].as_i32()?;
        // The public negative-length check precedes the virtual property getter.
        let size = if cfb {
            args[3].as_i32()?
        } else if input_length < 0 {
            0
        } else {
            custom::block_size(vm, receiver)?
        };
        let n = lengths(vm, input_length, args[2].as_i32()?, size, cfb)?;
        return Ok(Some(int(n)));
    }
    if custom::is_core(&e.name) {
        return custom::base_core(vm, e, args, p, ret, family);
    }
    if matches!(
        e.name.as_str(),
        "EncryptEcb"
            | "DecryptEcb"
            | "TryEncryptEcb"
            | "TryDecryptEcb"
            | "EncryptCbc"
            | "DecryptCbc"
            | "TryEncryptCbc"
            | "TryDecryptCbc"
            | "EncryptCfb"
            | "DecryptCfb"
            | "TryEncryptCfb"
            | "TryDecryptCfb"
    ) {
        return one_shot(vm, e, args, p, ret);
    }
    Err(unsupported(e))
}

#[cfg(test)]
#[path = "symmetric_resource_tests.rs"]
mod resource_tests;
