// SPDX-License-Identifier: MPL-2.0
//! System.Buffers.Text.Base64 works on caller-owned spans. In particular a
//! failing decoder may modify bytes beyond the reported written prefix.
use super::*;

const STATUS: &str = "System.Buffers.OperationStatus";
const MAX_INPUT: i32 = i32::MAX / 4 * 3;
#[derive(Clone, Copy, PartialEq)]
enum Status {
    Done,
    DestinationTooSmall,
    NeedMoreData,
    InvalidData,
}

fn max_encoded(vm: &mut Runtime, n: i32) -> VmResult<usize> {
    if !(0..=MAX_INPUT).contains(&n) {
        return Err(argument(vm, "System.ArgumentOutOfRangeException", "length"));
    }
    Ok((n as usize).div_ceil(3) * 4)
}

fn encode_block(
    vm: &mut Runtime,
    src: &Value,
    idx: usize,
    size: usize,
    dst: &Value,
    offset: usize,
) -> Result<()> {
    let a = byte_at(vm, src, idx)?;
    let b = if size > 1 {
        byte_at(vm, src, idx + 1)?
    } else {
        0
    };
    let c = if size > 2 {
        byte_at(vm, src, idx + 2)?
    } else {
        0
    };
    let bytes = [
        ALPHABET[(a >> 2) as usize],
        ALPHABET[(((a & 3) << 4) | (b >> 4)) as usize],
        if size > 1 {
            ALPHABET[(((b & 15) << 2) | (c >> 6)) as usize]
        } else {
            b'='
        },
        if size > 2 {
            ALPHABET[(c & 63) as usize]
        } else {
            b'='
        },
    ];
    write_bytes(vm, dst, offset, &bytes)
}

fn encode_bytes(
    vm: &mut Runtime,
    src: &Value,
    n: usize,
    dest: &Value,
    cap: usize,
    last: bool,
) -> Result<(Status, usize, usize)> {
    let fits = n.div_ceil(3) <= cap / 4;
    let groups = (n / 3).min(cap / 4);
    for i in 0..groups {
        encode_block(vm, src, i * 3, 3, dest, i * 4)?;
    }
    let consumed = groups * 3;
    let written = groups * 4;
    Ok(if !fits {
        (Status::DestinationTooSmall, consumed, written)
    } else if consumed == n {
        (Status::Done, n, written)
    } else if !last {
        (Status::NeedMoreData, consumed, written)
    } else {
        encode_block(vm, src, consumed, n - consumed, dest, written)?;
        (Status::Done, n, written + 4)
    })
}

fn validate(vm: &mut Runtime, src: &Value, n: usize) -> Result<Option<usize>> {
    let mut count = 0;
    let mut pad = 0;
    for i in 0..n {
        let ch = vm
            .read_byref(&vm.span_element_address(src, i as i32)?)?
            .as_i32()? as u16;
        if whitespace(ch) {
            continue;
        }
        if ch == 61 {
            pad += 1;
            if pad > 2 {
                return Ok(None);
            }
        } else if pad != 0 || digit(ch).is_none() {
            return Ok(None);
        }
        count += 1;
    }
    Ok((count % 4 == 0).then(|| count / 4 * 3 - pad))
}

// One contiguous run, without discarding whitespace. The caller decides
// whether an invalid run should resume on a whitespace-tolerant boundary.
fn run(
    vm: &mut Runtime,
    src: &Value,
    start: usize,
    n: usize,
    dst: &Value,
    offset: usize,
    cap: usize,
    last: bool,
) -> Result<(Status, usize, usize)> {
    if n == 0 {
        return Ok((Status::Done, 0, 0));
    }
    let blocks = n / 4;
    let regular = blocks.saturating_sub(usize::from(last));
    let room = cap / 3;
    let mut c = 0;
    let mut w = 0;
    // Decode 16 symbols into one 16-byte write when the destination
    // can accommodate the extra four bytes. They are zero in CoreCLR's
    // 128-bit path, observable if the following quartet is invalid.
    let bulk_input = if cap + 2 < blocks * 3 {
        room * 4
    } else {
        blocks * 4
    };
    while c + 24 <= bulk_input {
        let mut packed = [0; 16];
        let mut valid = true;
        for j in 0..4 {
            let mut symbols = [0; 4];
            for (k, symbol) in symbols.iter_mut().enumerate() {
                *symbol = u16::from(byte_at(vm, src, start + c + 4 * j + k)?);
            }
            let Some((out, _)) = quartet(&symbols, false) else {
                valid = false;
                break;
            };
            packed[j * 3..j * 3 + 3].copy_from_slice(&out);
        }
        if !valid {
            break;
        }
        write_bytes(vm, dst, offset + w, &packed)?;
        c += 16;
        w += 12;
    }
    for i in c / 4..blocks {
        if i < regular && i >= room {
            break;
        }
        let mut chars = [0; 4];
        for (j, ch) in chars.iter_mut().enumerate() {
            *ch = u16::from(byte_at(vm, src, start + c + j)?);
        }
        let Some((out, len)) = quartet(&chars, last && i == regular) else {
            return Ok((Status::InvalidData, c, w));
        };
        if len > cap - w {
            break;
        }
        write_bytes(vm, dst, offset + w, &out[..len])?;
        c += 4;
        w += len;
    }
    let status = if c == n {
        Status::Done
    } else if last && n % 4 != 0 {
        Status::InvalidData
    } else if c / 4 < blocks {
        Status::DestinationTooSmall
    } else {
        Status::NeedMoreData
    };
    Ok((status, c, w))
}

fn gather(
    vm: &mut Runtime,
    src: &Value,
    index: &mut usize,
    n: usize,
) -> Result<([u16; 4], usize, usize)> {
    let mut group = [0; 4];
    let mut used = 0;
    let begin = *index;
    while *index < n && used < 4 {
        let ch = u16::from(byte_at(vm, src, *index)?);
        *index += 1;
        if !whitespace(ch) {
            group[used] = ch;
            used += 1;
        }
    }
    Ok((group, used, *index - begin - used))
}

fn decode_bytes(
    vm: &mut Runtime,
    src: &Value,
    n: usize,
    dst: &Value,
    cap: usize,
    last: bool,
) -> Result<(Status, usize, usize)> {
    let (mut c, mut w) = (0, 0);
    loop {
        let (status, consumed, written) = run(vm, src, c, n - c, dst, w, cap - w, last)?;
        c += consumed;
        w += written;
        if status != Status::InvalidData {
            return Ok((status, c, w));
        }
        let begin = c;
        while c < n && whitespace(u16::from(byte_at(vm, src, c)?)) {
            c += 1;
        }
        if c == n {
            return Ok((Status::Done, c, w));
        }
        if begin == c {
            break;
        }
    }
    let mut index = c;
    while index < n {
        let (group, used, skipped) = gather(vm, src, &mut index, n)?;
        c += skipped;
        if used == 0 {
            break;
        }
        if used != 4 {
            return Ok((
                if last {
                    Status::InvalidData
                } else {
                    Status::NeedMoreData
                },
                c,
                w,
            ));
        }
        let another = n - index >= 4 && group[2] != 61 && group[3] != 61;
        let final_group = last && !another;
        if !final_group && cap - w < 3 {
            return Ok((Status::DestinationTooSmall, c, w));
        }
        let Some((out, len)) = quartet(&group, final_group) else {
            return Ok((Status::InvalidData, c, w));
        };
        if cap - w < len {
            return Ok((Status::DestinationTooSmall, c, w));
        }
        write_bytes(vm, dst, w, &out[..len])?;
        if !another {
            while index < n {
                if !whitespace(u16::from(byte_at(vm, src, index)?)) {
                    return Ok((Status::InvalidData, c, w));
                }
                c += 1;
                index += 1;
            }
        }
        c += 4;
        w += len;
    }
    Ok((Status::Done, c, w))
}

fn decode_in_place(vm: &mut Runtime, src: &Value, n: usize) -> Result<(Status, usize)> {
    let mut index = 0;
    let mut written = 0;
    let mut padded = 0;
    while index < n {
        let (group, len, _) = gather(vm, src, &mut index, n)?;
        if len == 0 {
            break;
        }
        if len != 4 {
            return Ok((Status::InvalidData, written));
        }
        if padded != 0 {
            return Ok((Status::InvalidData, written - padded));
        }
        let Some((out, len)) = quartet(&group, true) else {
            return Ok((Status::InvalidData, written));
        };
        write_bytes(vm, src, written, &out[..len])?;
        written += len;
        if len < 3 {
            padded = len;
        }
    }
    Ok((Status::Done, written))
}

pub(in crate::runtime) fn evaluate(
    vm: &mut Runtime,
    e: &ExternalMethod,
    key: &MethodKey,
    args: &[Value],
) -> VmResult<Value> {
    let ret = vm.resolve_sig(e.assembly, &e.signature.return_type, &[], &[])?;
    let ret = vm.type_name(&ret)?;
    let p = &key.parameter_types;
    if !key.is_static
        || e.signature.explicit_this
        || e.signature.sentinel.is_some()
        || e.signature.calling_convention != 0
        || e.signature.generic_arity != 0
        || !e.owner.generic_args.is_empty()
        || !e.method_args.is_empty()
        || args.len() != p.len()
    {
        return Err(missing());
    }
    let status = match e.name.as_str() {
        "GetMaxEncodedToUtf8Length" if p == &[INT] && ret == INT => {
            return Ok(Value::I32(max_encoded(vm, args[0].as_i32()?)? as i32));
        }
        "GetMaxDecodedFromUtf8Length" if p == &[INT] && ret == INT => {
            let len = args[0].as_i32()?;
            if len < 0 {
                return Err(argument(vm, "System.ArgumentOutOfRangeException", "length"));
            }
            return Ok(Value::I32(len / 4 * 3));
        }
        "IsValid"
            if (p == &[READ_BYTES]
                || p == &[READ_CHARS]
                || p == &[READ_BYTES, INT_REF]
                || p == &[READ_CHARS, INT_REF])
                && ret == BOOL =>
        {
            let (src, n) =
                checked_span(vm, &args[0], if p[0] == READ_BYTES { 5 } else { 3 }, true)?;
            work(vm, n)?;
            let len = validate(vm, &src, n)?;
            if p.len() == 2 {
                output(vm, &args[1], len.unwrap_or(0) as i32)?;
            }
            return Ok(Value::I32(i32::from(len.is_some())));
        }
        "DecodeFromUtf8" | "EncodeToUtf8"
            if p == &[READ_BYTES, WRITE_BYTES, INT_REF, INT_REF, BOOL] && ret == STATUS =>
        {
            let (src, n) = checked_span(vm, &args[0], 5, true)?;
            let (dst, cap) = checked_span(vm, &args[1], 5, false)?;
            let last = args[4].as_i32()? != 0;
            work(vm, n)?;
            let (status, c, w) = if e.name == "DecodeFromUtf8" {
                decode_bytes(vm, &src, n, &dst, cap, last)?
            } else {
                encode_bytes(vm, &src, n, &dst, cap, last)?
            };
            output(vm, &args[2], c as i32)?;
            output(vm, &args[3], w as i32)?;
            status
        }
        "EncodeToUtf8InPlace" if p == &[WRITE_BYTES, INT, INT_REF] && ret == STATUS => {
            let (src, cap) = checked_span(vm, &args[0], 5, false)?;
            let n = args[1].as_i32()?;
            let len = if cap == 0 { 0 } else { max_encoded(vm, n)? };
            if len > cap {
                output(vm, &args[2], 0)?;
                Status::DestinationTooSmall
            } else {
                work(vm, len)?;
                for i in (0..len / 4).rev() {
                    encode_block(vm, &src, i * 3, (n as usize - i * 3).min(3), &src, i * 4)?;
                }
                output(vm, &args[2], len as i32)?;
                Status::Done
            }
        }
        "DecodeFromUtf8InPlace" if p == &[WRITE_BYTES, INT_REF] && ret == STATUS => {
            let (src, n) = checked_span(vm, &args[0], 5, false)?;
            work(vm, n)?;
            let (status, w) = decode_in_place(vm, &src, n)?;
            output(vm, &args[1], w as i32)?;
            status
        }
        _ => return Err(missing()),
    };
    Ok(Value::I32(status as i32))
}
