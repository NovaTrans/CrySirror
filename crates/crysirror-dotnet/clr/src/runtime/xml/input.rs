//! Incremental managed endpoint I/O. Only a fixed read block, an undecoded
//! suffix (at most three bytes / one surrogate), and unread XML text survive.
use super::*;
const BLOCK: usize = 4096;

pub(super) fn initialize(vm: &mut Runtime, r: &Value) -> VmResult<()> {
    let kind = int(vm, r, ENDPOINT_KIND)?;
    vm.heap.check_array_allocation(BLOCK, 1, &Value::I32(0))?;
    let buffer = Value::Object(vm.make_array(
        TypeHandle::builtin(if kind == 2 { 5 } else { 3 }),
        vec![Value::I32(0); BLOCK],
    )?);
    vm.transient_roots.push(buffer.clone());
    set(vm, r, INPUT_BLOCK, buffer)?;
    let mut input = String::new();
    let mut input_units = 0;
    // CoreCLR performs one TextReader block read during Create. Stream startup
    // additionally gathers the four-byte encoding signature across short reads.
    fill(vm, r, &mut input, &mut input_units)?;
    if kind == 2 {
        while int(vm, r, CODEC)? == 0 && int(vm, r, INPUT_EOF)? == 0 {
            fill(vm, r, &mut input, &mut input_units)?;
        }
    }
    save(vm, r, &input)?;
    Ok(())
}

pub(super) fn save(vm: &mut Runtime, r: &Value, input: &str) -> Result<()> {
    let v = string(vm, input)?;
    set(vm, r, TEXT, v)
}

fn pending_error(vm: &mut Runtime, r: &Value, message: &str) -> Result<()> {
    let value = string(vm, message)?;
    set(vm, r, DECODE_ERROR, value)
}

fn utf16(vm: &mut Runtime, r: &Value, raw: &[u16], eof: bool) -> Result<String> {
    let mut output = String::new();
    let mut high = int(vm, r, SURROGATE)? as u16;
    for &unit in raw {
        if high != 0 {
            if !(0xdc00..=0xdfff).contains(&unit) {
                pending_error(vm, r, "Invalid UTF-16 surrogate pair in XML input.")?;
                high = 0;
                break;
            }
            let scalar = 0x10000 + (((high as u32 - 0xd800) << 10) | (unit as u32 - 0xdc00));
            output.push(char::from_u32(scalar).unwrap());
            high = 0;
        } else if (0xd800..=0xdbff).contains(&unit) {
            high = unit;
        } else if (0xdc00..=0xdfff).contains(&unit) {
            pending_error(vm, r, "Unexpected low surrogate in XML input.")?;
            break;
        } else {
            output.push(char::from_u32(unit as u32).unwrap());
        }
    }
    if eof && high != 0 {
        pending_error(vm, r, "Incomplete UTF-16 surrogate pair in XML input.")?;
        high = 0;
    }
    set(vm, r, SURROGATE, Value::I32(high as i32))?;
    Ok(output)
}

fn carry(vm: &mut Runtime, r: &Value, bytes: &[u8]) -> Result<()> {
    if bytes.len() > 3 {
        return Err(invalid("XML decoder suffix is too large"));
    }
    let mut packed = 0i64;
    for (n, byte) in bytes.iter().enumerate() {
        packed |= (*byte as i64) << (n * 8);
    }
    set(vm, r, BYTE_CARRY, Value::I64(packed))?;
    set(vm, r, BYTE_COUNT, Value::I32(bytes.len() as i32))
}

fn bytes(vm: &mut Runtime, r: &Value, raw: &[u8], eof: bool) -> Result<String> {
    let pending = number(vm, r, BYTE_CARRY)?;
    let mut all = Vec::with_capacity(raw.len() + 3);
    for n in 0..int(vm, r, BYTE_COUNT)? {
        all.push((pending >> (n * 8)) as u8);
    }
    all.extend_from_slice(raw);
    let mut codec = int(vm, r, CODEC)?;
    if codec == 0 {
        if all.len() < 4 && !eof {
            carry(vm, r, &all)?;
            return Ok(String::new());
        }
        let (mode, skip) = if all.starts_with(&[0, 0, 0xfe, 0xff])
            || all.starts_with(&[0xff, 0xfe, 0, 0])
            || all.starts_with(&[0, 0, 0, 0x3c])
            || all.starts_with(&[0x3c, 0, 0, 0])
        {
            return Err(Error::Unsupported(
                "XML stream UTF-32 encoding is outside the synchronous UTF-8/UTF-16 profile".into(),
            ));
        } else if all.starts_with(&[0xff, 0xfe]) {
            (2, 2)
        } else if all.starts_with(&[0xfe, 0xff]) {
            (3, 2)
        } else if all.starts_with(&[0, 0x3c, 0, 0x3f]) {
            (3, 0)
        } else if all.starts_with(&[0x3c, 0, 0x3f, 0]) {
            (2, 0)
        } else if all.starts_with(&[0xef, 0xbb, 0xbf]) {
            (1, 3)
        } else {
            (1, 0)
        };
        codec = mode;
        set(vm, r, CODEC, Value::I32(codec))?;
        all.drain(..skip);
    }
    carry(vm, r, &[])?;
    if codec == 1 {
        match std::str::from_utf8(&all) {
            Ok(s) => Ok(s.to_owned()),
            Err(error) => {
                let prefix = std::str::from_utf8(&all[..error.valid_up_to()])
                    .unwrap()
                    .to_owned();
                if error.error_len().is_none() && !eof {
                    carry(vm, r, &all[error.valid_up_to()..])?;
                } else {
                    pending_error(vm, r, "Invalid or incomplete UTF-8 in XML input.")?;
                }
                Ok(prefix)
            }
        }
    } else {
        if all.len() % 2 != 0 {
            if eof {
                pending_error(vm, r, "Incomplete UTF-16 byte sequence in XML input.")?;
            } else {
                carry(vm, r, &all[all.len() - 1..])?;
            }
        }
        let raw: Vec<u16> = all
            .chunks_exact(2)
            .map(|b| {
                if codec == 2 {
                    u16::from_le_bytes([b[0], b[1]])
                } else {
                    u16::from_be_bytes([b[0], b[1]])
                }
            })
            .collect();
        utf16(vm, r, &raw, eof)
    }
}

pub(super) fn fill(
    vm: &mut Runtime,
    r: &Value,
    input: &mut String,
    input_units: &mut usize,
) -> VmResult<()> {
    let error = get(vm, r, DECODE_ERROR)?;
    if !matches!(error, Value::Null) {
        set(vm, r, STATE, Value::I32(2))?;
        return Err(xml_error(&text(vm, &error)?).into());
    }
    if int(vm, r, INPUT_EOF)? != 0 {
        return Ok(());
    }
    let source = get(vm, r, SOURCE)?;
    let block = get(vm, r, INPUT_BLOCK)?;
    let kind = int(vm, r, ENDPOINT_KIND)?;
    let mut used = int(vm, r, INPUT_USED)? as usize;
    if used == BLOCK {
        used = 0;
    }
    let count = BLOCK - used;
    set(vm, r, INPUT_CALLBACK_FAILED, Value::I32(0))?;
    let returned = virtual_call(
        vm,
        &source,
        if kind == 2 {
            "System.IO.Stream"
        } else {
            "System.IO.TextReader"
        },
        "Read",
        vec![
            TypeSig::SzArray(Box::new(if kind == 2 {
                TypeSig::U1
            } else {
                TypeSig::Char
            })),
            TypeSig::I4,
            TypeSig::I4,
        ],
        TypeSig::I4,
        &[
            block.clone(),
            Value::I32(used as i32),
            Value::I32(count as i32),
        ],
    );
    let returned = match returned {
        Ok(value) => value,
        Err(error) => {
            set(vm, r, INPUT_CALLBACK_FAILED, Value::I32(1))?;
            return Err(error);
        }
    };
    let n = returned
        .ok_or_else(|| invalid("XML endpoint Read returned void"))?
        .as_i32()?;
    if n < 0 || n as usize > count {
        return Err(invalid("XML endpoint returned an invalid read count").into());
    }
    let n = n as usize;
    work(vm, n)?;
    set(vm, r, INPUT_USED, Value::I32((used + n) as i32))?;
    let eof = n == 0;
    if eof {
        set(vm, r, INPUT_EOF, Value::I32(1))?;
    }
    let mut decoded = if kind == 2 {
        let all = vm.io_bytes(&block)?;
        bytes(vm, r, &all[used..used + n], eof)?
    } else {
        let ObjectData::Array { elements, .. } = vm.heap.get(block.as_object()?)? else {
            return Err(invalid("XML text input buffer").into());
        };
        let raw: Vec<u16> = elements.slice_vec(used..used + n)?.into_iter()
            .map(|v| v.as_i32().map(|c| c as u16))
            .collect::<Result<_>>()?;
        utf16(vm, r, &raw, eof)?
    };
    let received = if kind == 1 {
        n
    } else {
        decoded.encode_utf16().count()
    };
    let before = number(vm, r, TOTAL_CHARS)?;
    let total = before
        .checked_add(received as i64)
        .ok_or_else(|| Error::ResourceLimit("XML character counter overflow".into()))?;
    set(vm, r, TOTAL_CHARS, Value::I64(total))?;
    let settings = get(vm, r, SETTINGS)?;
    let max = number(vm, &settings, MAX_CHARS)?;
    if max > 0 && total > max {
        set(vm, r, STATE, Value::I32(2))?;
        return Err(xml_error("MaxCharactersInDocument exceeded.").into());
    }
    if before == 0 && decoded.starts_with('\u{feff}') {
        decoded.remove(0);
    }
    let length = input_units
        .checked_add(decoded.encode_utf16().count())
        .ok_or_else(|| Error::ResourceLimit("XML input buffer overflow".into()))?;
    vm.heap.check_string_allocation(length)?;
    input
        .try_reserve(decoded.len())
        .map_err(|_| Error::ResourceLimit("XML input buffer".into()))?;
    input.push_str(&decoded);
    *input_units = length;
    Ok(())
}
