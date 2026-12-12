// SPDX-License-Identifier: MPL-2.0
//! Bounded MS-NRBF (`BinaryFormatter`) host binding for Unity Mono players
//! whose original save files wrap `byte[]` or `string` payloads in
//! `BinaryFormatter.Serialize` / `Deserialize`.
//!
//! Arbitrary object-graph deserialization remains rejected with
//! `System.NotSupportedException`; only primitive `byte[]`
//! (`ArraySinglePrimitive`, Byte=2), `string` (`BinaryObjectString`) and `null`
//! (`ObjectNull`) are encoded/decoded, matching the exact Windows .NET MS-NRBF
//! wire layout so original save files interchange byte-for-byte.
use super::on;
use crate::native::{R, Shared};
use crysirror_dotnet::clr::{Error, Runtime, Value, value::ObjectData};

const BF: &str = "System.Runtime.Serialization.Formatters.Binary.BinaryFormatter";
const MAX_PAYLOAD_BYTES: usize = 64 << 20;

const REC_HEADER: u8 = 0x00;
const REC_STRING: u8 = 0x06;
const REC_NULL: u8 = 0x0A;
const REC_END: u8 = 0x0B;
const REC_ARRAY_PRIM: u8 = 0x0F;
const PRIM_BYTE: u8 = 2;

fn not_supported(msg: &str) -> Error {
    Error::Managed {
        type_name: "System.NotSupportedException".into(),
        message: msg.into(),
        stack_trace: Vec::new(),
    }
}

fn serialization_err(msg: &str) -> Error {
    Error::Managed {
        type_name: "System.Runtime.Serialization.SerializationException".into(),
        message: msg.into(),
        stack_trace: Vec::new(),
    }
}

fn write_7bit_len(out: &mut Vec<u8>, mut len: usize) {
    loop {
        let mut b = (len & 0x7f) as u8;
        len >>= 7;
        if len != 0 {
            b |= 0x80;
        }
        out.push(b);
        if len == 0 {
            break;
        }
    }
}

fn read_7bit_len(data: &[u8], pos: &mut usize) -> R<usize> {
    let mut result = 0usize;
    let mut shift = 0u32;
    loop {
        if *pos >= data.len() || shift >= 35 {
            return Err(serialization_err("invalid MS-NRBF 7-bit string length"));
        }
        let b = data[*pos];
        *pos += 1;
        result |= usize::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Ok(result);
        }
        shift += 7;
    }
}

fn encode_header(out: &mut Vec<u8>, root_id: i32) {
    out.push(REC_HEADER);
    out.extend_from_slice(&root_id.to_le_bytes());
    out.extend_from_slice(&(-1i32).to_le_bytes());
    out.extend_from_slice(&1i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
}

fn encode_bytes(bytes: &[u8]) -> R<Vec<u8>> {
    if bytes.len() > MAX_PAYLOAD_BYTES {
        return Err(serialization_err("BinaryFormatter byte[] exceeds 64 MiB limit"));
    }
    let mut out = Vec::with_capacity(28 + bytes.len());
    encode_header(&mut out, 1);
    out.push(REC_ARRAY_PRIM);
    out.extend_from_slice(&1i32.to_le_bytes());
    out.extend_from_slice(&(bytes.len() as i32).to_le_bytes());
    out.push(PRIM_BYTE);
    out.extend_from_slice(bytes);
    out.push(REC_END);
    Ok(out)
}

fn encode_string(text: &str) -> R<Vec<u8>> {
    let raw = text.as_bytes();
    if raw.len() > MAX_PAYLOAD_BYTES {
        return Err(serialization_err("BinaryFormatter string exceeds 64 MiB limit"));
    }
    let mut out = Vec::with_capacity(28 + raw.len());
    encode_header(&mut out, 1);
    out.push(REC_STRING);
    out.extend_from_slice(&1i32.to_le_bytes());
    write_7bit_len(&mut out, raw.len());
    out.extend_from_slice(raw);
    out.push(REC_END);
    Ok(out)
}

enum Decoded {
    Null,
    Bytes(Vec<u8>),
    String(String),
}

fn decode_nrbf(data: &[u8]) -> R<Decoded> {
    if data.len() < 18 || data[0] != REC_HEADER {
        return Err(serialization_err("missing MS-NRBF SerializedStreamHeader"));
    }
    let major = i32::from_le_bytes(data[9..13].try_into().unwrap());
    if major != 1 {
        return Err(serialization_err("unsupported MS-NRBF major version"));
    }
    let mut pos = 17;
    let rec = *data.get(pos).ok_or_else(|| serialization_err("truncated MS-NRBF record"))?;
    pos += 1;
    let decoded = match rec {
        REC_NULL => Decoded::Null,
        REC_ARRAY_PRIM => {
            if pos + 9 > data.len() {
                return Err(serialization_err("truncated MS-NRBF ArraySinglePrimitive"));
            }
            let _object_id = i32::from_le_bytes(data[pos..pos + 4].try_into().unwrap());
            let len = i32::from_le_bytes(data[pos + 4..pos + 8].try_into().unwrap());
            let prim = data[pos + 8];
            pos += 9;
            if prim != PRIM_BYTE {
                return Err(not_supported(&format!(
                    "BinaryFormatter ArraySinglePrimitive type {prim} is not supported"
                )));
            }
            let len = usize::try_from(len)
                .ok()
                .filter(|&n| n <= MAX_PAYLOAD_BYTES && pos + n <= data.len())
                .ok_or_else(|| serialization_err("invalid MS-NRBF byte[] length"))?;
            let bytes = data[pos..pos + len].to_vec();
            pos += len;
            Decoded::Bytes(bytes)
        }
        REC_STRING => {
            if pos + 4 > data.len() {
                return Err(serialization_err("truncated MS-NRBF BinaryObjectString"));
            }
            let _object_id = i32::from_le_bytes(data[pos..pos + 4].try_into().unwrap());
            pos += 4;
            let len = read_7bit_len(data, &mut pos)?;
            if len > MAX_PAYLOAD_BYTES || pos + len > data.len() {
                return Err(serialization_err("invalid MS-NRBF string length"));
            }
            let text = std::str::from_utf8(&data[pos..pos + len])
                .map_err(|_| serialization_err("invalid UTF-8 in MS-NRBF string"))?
                .to_owned();
            pos += len;
            Decoded::String(text)
        }
        other => {
            return Err(not_supported(&format!(
                "BinaryFormatter record 0x{other:02x} is not supported"
            )));
        }
    };
    if data.get(pos) != Some(&REC_END) {
        return Err(serialization_err("missing MS-NRBF MessageEnd"));
    }
    Ok(decoded)
}

fn serialize_graph(vm: &mut Runtime, stream: &Value, graph: &Value) -> R<()> {
    if stream.is_null() {
        return Err(Error::Managed {
            type_name: "System.ArgumentNullException".into(),
            message: "serializationStream".into(),
            stack_trace: Vec::new(),
        });
    }
    let stream_obj = stream.as_object()?;
    let encoded = if graph.is_null() {
        let mut out = Vec::with_capacity(19);
        encode_header(&mut out, 0);
        out.push(REC_NULL);
        out.push(REC_END);
        out
    } else {
        let obj = graph.as_object()?;
        let byte_ty = vm.builtin("System.Byte");
        match vm.heap.get(obj)? {
            ObjectData::String(s) => encode_string(&String::from_utf16_lossy(s))?,
            ObjectData::Array {
                element_type,
                elements,
                ..
            } if *element_type == byte_ty => {
                let bytes: Vec<u8> = (0..elements.len())
                    .map(|i| elements.get(i).and_then(|v| v.as_i32().ok()).unwrap_or(0) as u8)
                    .collect();
                encode_bytes(&bytes)?
            }
            other => {
                let ty = match other {
                    ObjectData::Instance { ty, .. } | ObjectData::Boxed { ty, .. } => {
                        vm.type_name(ty).unwrap_or_default()
                    }
                    ObjectData::Array { element_type, .. } => {
                        format!("{}[]", vm.type_name(element_type).unwrap_or_default())
                    }
                    _ => "object".into(),
                };
                return Err(not_supported(&format!(
                    "BinaryFormatter.Serialize only supports byte[] and string in CrySirror Unity host (got {ty})"
                )));
            }
        }
    };
    vm.io_stream_write(stream_obj, &encoded)?;
    Ok(())
}

fn deserialize_graph(vm: &mut Runtime, stream: &Value) -> R<Value> {
    if stream.is_null() {
        return Err(Error::Managed {
            type_name: "System.ArgumentNullException".into(),
            message: "serializationStream".into(),
            stack_trace: Vec::new(),
        });
    }
    let stream_obj = stream.as_object()?;
    let mut raw = Vec::new();
    loop {
        let chunk = vm.io_stream_read(stream_obj, 65536)?;
        if chunk.is_empty() {
            break;
        }
        if raw.len() + chunk.len() > MAX_PAYLOAD_BYTES + 64 {
            return Err(serialization_err("BinaryFormatter stream exceeds 64 MiB limit"));
        }
        raw.extend_from_slice(&chunk);
    }
    match decode_nrbf(&raw)? {
        Decoded::Null => Ok(Value::Null),
        Decoded::Bytes(bytes) => {
            let ty = vm.builtin("System.Byte");
            let values = bytes.into_iter().map(|b| Value::I32(i32::from(b))).collect();
            Ok(Value::Object(vm.new_array(ty, values)?))
        }
        Decoded::String(text) => Ok(Value::Object(vm.string(&text)?)),
    }
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, BF, &["Serialize"], 2, false, |_, vm, a| {
        serialize_graph(vm, &a[1], &a[2])?;
        Ok(None)
    });
    on(vm, e, BF, &["Serialize"], 3, false, |_, vm, a| {
        serialize_graph(vm, &a[1], &a[2])?;
        Ok(None)
    });
    on(vm, e, BF, &["Deserialize"], 1, false, |_, vm, a| {
        deserialize_graph(vm, &a[1]).map(Some)
    });
    on(vm, e, BF, &["Deserialize"], 2, false, |_, vm, a| {
        deserialize_graph(vm, &a[1]).map(Some)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nrbf_byte_array_round_trips_exact_layout() {
        let payload = br#"{"language":"japanese"}"#;
        let wire = encode_bytes(payload).unwrap();
        assert_eq!(wire[0], 0x00);
        assert_eq!(wire[17], 0x0F);
        assert_eq!(wire[26], 2);
        assert_eq!(*wire.last().unwrap(), 0x0B);
        match decode_nrbf(&wire).unwrap() {
            Decoded::Bytes(out) => assert_eq!(out, payload),
            _ => panic!("expected byte array"),
        }
    }

    #[test]
    fn nrbf_string_round_trips() {
        let wire = encode_string("レイジングループ").unwrap();
        match decode_nrbf(&wire).unwrap() {
            Decoded::String(s) => assert_eq!(s, "レイジングループ"),
            _ => panic!("expected string"),
        }
    }
}
