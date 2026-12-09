//! Stateful text encodings. Every persistent reference, including guest
//! fallback buffers, is an ordinary exact-GC-traced managed field.
use super::*;
mod api;
mod codec;
mod fallback;
mod single_byte;
mod spans;
#[cfg(test)]
mod tests;

const ENC: &str = "System.Text.Encoding";
const ENCODER: &str = "System.Text.Encoder";
const DECODER: &str = "System.Text.Decoder";
const EF: &str = "System.Text.EncoderFallback";
const DF: &str = "System.Text.DecoderFallback";
const EB: &str = "System.Text.EncoderFallbackBuffer";
const DB: &str = "System.Text.DecoderFallbackBuffer";
// These three fields are the existing IO reader/writer encoding descriptor.
const KIND: u32 = 0xfe10_000b;
const BOM: u32 = 0xfe10_000c;
const STRICT: u32 = 0xfe10_000d;
const ENCODE_FALLBACK: u32 = 0xfe60_0001;
const DECODE_FALLBACK: u32 = 0xfe60_0002;
const READ_ONLY: u32 = 0xfe60_0003;
const FALLBACK: u32 = 0xfe60_0004;
const BUFFER: u32 = 0xfe60_0005;
const HIGH: u32 = 0xfe60_0006;
const PENDING: u32 = 0xfe60_0007;
const TEXT: u32 = 0xfe60_0008;
const CURSOR: u32 = 0xfe60_0009;
const REPEAT: u32 = 0xfe60_000a;
// The CodePages assembly's NLS state shadows the public Encoder/Decoder
// fallback fields with its own internal fallback and buffer.
const PUBLIC_FALLBACK: u32 = 0xfe60_000b;
const PUBLIC_BUFFER: u32 = 0xfe60_000c;
const CACHE: u32 = 0xfe60_0100;
const PROVIDER: u32 = 0xfe60_0200;
const BEST_FIT: u32 = 0xfe60_0201;

#[derive(Clone)]
enum Shape {
    Primitive(u32),
    Named(&'static str),
    Array(u32),
    ByRef(u32),
    Span(u32, bool),
    Pointer(u32),
}
use Shape::{Array as A, ByRef as R, Named as N, Pointer as T, Primitive as P, Span as S};

/// A borrowed view of live conversion storage. Fallback callbacks can modify
/// unread input or observe an already-written prefix; copying the input and
/// output through temporary managed arrays would change those semantics.
#[derive(Clone, Copy)]
enum EncodingBuffer<'a> {
    Array(ObjectRef, usize),
    Span(&'a Value),
}

pub(super) fn io_single_byte(kind: i32, unit: u16) -> Option<u8> {
    match kind {
        3 if unit <= 127 => Some(unit as u8),
        6 if unit <= 255 => Some(unit as u8),
        7 => single_byte::encode(unit).map(|n| n as u8),
        _ => None,
    }
}
pub(super) fn io_single_byte_best_fit(kind: i32, unit: u16) -> u8 {
    if kind == 3 {
        b'?'
    } else {
        let fit = single_byte::best_fit(kind, unit);
        if kind == 6 {
            fit as u8
        } else {
            single_byte::encode(fit).unwrap_or(b'?' as u16) as u8
        }
    }
}
pub(super) fn io_single_byte_decode(kind: i32, byte: u8) -> u16 {
    if kind == 7 {
        single_byte::decode(byte)
    } else {
        u16::from(byte)
    }
}

fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("encoding overload {} {:?}", e.name, e.signature)).into()
}
fn argument(message: &str) -> Error {
    managed("System.ArgumentException", message)
}
fn range(message: &str) -> Error {
    managed("System.ArgumentOutOfRangeException", message)
}
fn null(message: &str) -> Error {
    managed("System.ArgumentNullException", message)
}
fn encoding_type(name: &str) -> bool {
    matches!(
        name,
        ENC | "System.Text.UTF8Encoding"
            | "System.Text.UnicodeEncoding"
            | "System.Text.UTF32Encoding"
            | "System.Text.ASCIIEncoding"
            | "System.Text.Latin1Encoding"
            | "System.Text.SBCSCodePageEncoding"
    )
}
fn state_type(name: &str) -> bool {
    matches!(
        name,
        ENCODER | DECODER | "System.Text.EncoderNLS" | "System.Text.DecoderNLS"
    )
}
fn fallback_type(name: &str) -> bool {
    matches!(
        name,
        EF | DF
            | EB
            | DB
            | "System.Text.EncoderReplacementFallback"
            | "System.Text.DecoderReplacementFallback"
            | "System.Text.EncoderExceptionFallback"
            | "System.Text.DecoderExceptionFallback"
            | "System.Text.EncoderLatin1BestFitFallback"
            | "System.Text.EncoderLatin1BestFitFallbackBuffer"
            | "System.Text.InternalEncoderBestFitFallback"
            | "System.Text.InternalEncoderBestFitFallbackBuffer"
            | "System.Text.EncoderReplacementFallbackBuffer"
            | "System.Text.DecoderReplacementFallbackBuffer"
            | "System.Text.EncoderExceptionFallbackBuffer"
            | "System.Text.DecoderExceptionFallbackBuffer"
    )
}

impl Runtime {
    /// Construct an ordinary read-only encoding descriptor for XML defaults.
    /// The XML bridge never weakens the public Encoding signature checks.
    pub(in crate::runtime) fn xml_default_encoding(&mut self, unicode: bool) -> Result<ObjectRef> {
        self.enc_new(if unicode { 1 } else { 0 }, true)
    }

    // Legacy synchronous readers/writers keep a compact value descriptor.
    // Refuse a guest/custom fallback here rather than silently discard it.
    pub(crate) fn encoding_io_strictness(&self, object: ObjectRef) -> Result<Option<bool>> {
        let encoder = self.enc_field(object, ENCODE_FALLBACK)?;
        let decoder = self.enc_field(object, DECODE_FALLBACK)?;
        if matches!(encoder, Value::Null) && matches!(decoder, Value::Null) {
            return Ok(None);
        }
        let enc = self.object_type_data(self.heap.get(encoder.as_object()?)?);
        let dec = self.object_type_data(self.heap.get(decoder.as_object()?)?);
        let enc_name = self.base_type_name(&enc)?;
        let dec_name = self.base_type_name(&dec)?;
        if enc.is_builtin()
            && dec.is_builtin()
            && enc_name == "System.Text.EncoderExceptionFallback"
            && dec_name == "System.Text.DecoderExceptionFallback"
        {
            return Ok(Some(true));
        }
        let expected = if matches!(self.enc_int(object, KIND)?, 3 | 6 | 7) {
            63
        } else {
            0xfffd
        };
        if enc.is_builtin()
            && dec.is_builtin()
            && dec_name == "System.Text.DecoderReplacementFallback"
            && self.string_value(&self.enc_field(decoder.as_object()?, TEXT)?)? == [expected]
            && (matches!(
                enc_name.as_str(),
                "System.Text.EncoderLatin1BestFitFallback"
                    | "System.Text.InternalEncoderBestFitFallback"
            ) || enc_name == "System.Text.EncoderReplacementFallback"
                && self.string_value(&self.enc_field(encoder.as_object()?, TEXT)?)? == [expected])
        {
            return Ok(Some(false));
        }
        Err(Error::Unsupported("custom/mixed encoding fallback in legacy synchronous stream descriptor; use Encoder/Decoder buffers explicitly".into()))
    }
    pub(crate) fn encoding_runtime_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        let mut name = self.base_type_name(&e.owner).ok()?;
        if name == "System.ICloneable" && e.signature.has_this {
            let actual = self.value_type(args.first()?).ok()?;
            let actual_name = self.base_type_name(&actual).ok()?;
            if actual.is_builtin() && encoding_type(&actual_name) {
                if e.name != "Clone" {
                    return Some(Err(unsupported(e)));
                }
                name = actual_name;
            }
        }
        if !e.owner.is_builtin()
            || !(encoding_type(&name)
                || state_type(&name)
                || fallback_type(&name)
                || matches!(
                    name.as_str(),
                    "System.Text.EncodingProvider" | "System.Text.CodePagesEncodingProvider"
                ))
        {
            return None;
        }
        Some((|| {
            if !e.owner.generic_args.is_empty()
                || !e.method_args.is_empty()
                || e.signature.explicit_this
                || e.signature.generic_arity != 0
                || e.signature.calling_convention != 0
                || e.signature.sentinel.is_some()
                || args.len() != e.signature.params.len() + usize::from(e.signature.has_this)
            {
                return Err(unsupported(e));
            }
            if e.signature.has_this {
                let receiver = self.deref(&args[0])?;
                if matches!(receiver, Value::Null) {
                    return Err(
                        managed("System.NullReferenceException", "encoding receiver").into(),
                    );
                }
                let actual = self.value_type(&receiver)?;
                if !self.type_assignable(&actual, &e.owner)? {
                    return Err(unsupported(e));
                }
                // The external slot can be declared on the abstract fallback
                // base while its built-in receiver implements the override.
                // Constructors and guest base calls retain their declared
                // owner; ordinary guest virtual overrides are resolved by the
                // runtime before reaching this intrinsic dispatcher.
                if e.name != ".ctor" && fallback_type(&name) && actual.is_builtin() {
                    if matches!(name.as_str(), EF | DF)
                        && !matches!(e.name.as_str(), "get_MaxCharCount" | "CreateFallbackBuffer")
                    {
                        return Err(unsupported(e));
                    }
                    let actual_name = self.base_type_name(&actual)?;
                    if fallback_type(&actual_name) {
                        name = actual_name;
                    }
                }
            }
            let mark = self.transient_roots.len();
            self.transient_roots.extend_from_slice(args);
            let result = if encoding_type(&name) {
                self.encoding_api(e, args, &name)
            } else if state_type(&name) {
                self.encoding_state_api(e, args, name.contains("Encoder"))
            } else if fallback_type(&name) {
                self.encoding_fallback_api(e, args, &name)
            } else {
                self.encoding_provider_api(e, args, &name)
            };
            self.transient_roots.truncate(mark);
            result
        })())
    }
    fn enc_signature(
        &mut self,
        e: &ExternalMethod,
        instance: bool,
        params: &[Shape],
        result: Shape,
    ) -> bool {
        e.signature.has_this == instance
            && e.signature.params.len() == params.len()
            && e.signature
                .params
                .iter()
                .zip(params)
                .all(|(s, p)| self.enc_shape(e, s, p))
            && self.enc_shape(e, &e.signature.return_type, &result)
    }
    fn enc_shape(&mut self, e: &ExternalMethod, s: &TypeSig, p: &Shape) -> bool {
        if let S(element, writable) = p {
            let TypeSig::GenericInst { is_value_type: true, args, .. } = s else {
                return false;
            };
            if args.len() != 1 || !self.enc_shape(e, &args[0], &P(*element)) {
                return false;
            }
            let mut expected = self.builtin_type(if *writable {
                "System.Span`1"
            } else {
                "System.ReadOnlySpan`1"
            });
            expected.generic_args.push(TypeHandle::builtin(*element));
            return self.resolve_sig(e.assembly, s, &[], &[]).ok().as_ref() == Some(&expected);
        }
        let (s, expected) = match (s, p) {
            (TypeSig::SzArray(s), A(t)) | (TypeSig::ByRef(s), R(t)) | (TypeSig::Ptr(s), T(t)) => {
                (&**s, TypeHandle::builtin(*t))
            }
            (_, P(t)) => (s, TypeHandle::builtin(*t)),
            (_, N(n)) => (s, self.builtin_type(n)),
            _ => return false,
        };
        let resolved = if e.assembly == usize::MAX {
            match s {
                TypeSig::Class(token) | TypeSig::ValueType(token) => {
                    Some(TypeHandle::builtin(*token))
                }
                _ => self.resolve_sig(e.assembly, s, &[], &[]).ok(),
            }
        } else {
            self.resolve_sig(e.assembly, s, &[], &[]).ok()
        };
        if resolved.as_ref() != Some(&expected) {
            return false;
        }
        match s {
            TypeSig::Class(_) => self.is_value_type(&expected) == Ok(false),
            TypeSig::ValueType(_) => self.is_value_type(&expected) == Ok(true),
            TypeSig::GenericInst { .. } | TypeSig::ByRef(_) | TypeSig::SzArray(_) => false,
            _ => true,
        }
    }
    fn enc_field(&self, o: ObjectRef, token: u32) -> Result<Value> {
        match self.heap.get(o)? {
            ObjectData::Instance { ty, fields } => Ok(fields
                .get(&FieldHandle::new(usize::MAX, token, ty.clone()))
                .cloned()
                .unwrap_or(Value::Null)),
            _ => Err(argument("encoding object must be an instance")),
        }
    }
    fn enc_set(&mut self, o: ObjectRef, token: u32, v: Value) -> Result<()> {
        match self.heap.get_mut(o)? {
            ObjectData::Instance { ty, fields } => {
                fields.insert(FieldHandle::new(usize::MAX, token, ty.clone()), v);
                Ok(())
            }
            _ => Err(argument("encoding object must be an instance")),
        }
    }
    fn enc_int(&self, o: ObjectRef, token: u32) -> Result<i32> {
        match self.enc_field(o, token)? {
            Value::Null => Ok(0),
            v => v.as_i32(),
        }
    }
    fn enc_array(&mut self, code: u32, units: &[u16]) -> Result<ObjectRef> {
        self.heap.allocate(ObjectData::Array {
            element_type: TypeHandle::builtin(code),
            lengths: vec![units.len()],
            lower_bounds: vec![0],
            elements: units.iter().map(|u| Value::I32(i32::from(*u))).collect(),
        })
    }
    fn enc_units(&self, v: &Value, code: u32) -> Result<Vec<u16>> {
        if matches!(v, Value::Null) {
            return Err(null("conversion buffer"));
        }
        match self.heap.get(v.as_object()?)? {
            ObjectData::Array {
                element_type,
                lengths,
                lower_bounds,
                elements,
            } if *element_type == TypeHandle::builtin(code)
                && lengths.len() == 1
                && lower_bounds == &[0] =>
            {
                elements
                    .iter()
                    .map(|v| v.as_i32().map(|v| v as u16))
                    .collect()
            }
            _ => Err(argument(
                "conversion requires a one-dimensional byte or char array",
            )),
        }
    }
    fn enc_slice(&self, v: &Value, index: &Value, count: &Value, code: u32) -> Result<Vec<u16>> {
        let data = self.enc_units(v, code)?;
        let start = usize::try_from(index.as_i32()?).map_err(|_| range("index"))?;
        let count = usize::try_from(count.as_i32()?).map_err(|_| range("count"))?;
        Ok(data
            .get(
                start
                    ..start
                        .checked_add(count)
                        .ok_or_else(|| range("buffer range"))?,
            )
            .ok_or_else(|| range("buffer range"))?
            .to_vec())
    }
    fn enc_write(&mut self, dest: Option<ObjectRef>, offset: usize, values: &[u16]) -> Result<()> {
        if let Some(o) = dest {
            match self.heap.get_mut(o)? {
                ObjectData::Array { elements, .. } => {
                    if offset.checked_add(values.len()).is_none_or(|end| end > elements.len()) {
                        return Err(argument("conversion output too small"));
                    }
                    for (k, value) in values.iter().enumerate() {
                        elements.set(offset + k, Value::I32(i32::from(*value)))?;
                    }
                }
                _ => return Err(argument("conversion output must be an array")),
            }
        }
        Ok(())
    }
    fn enc_tick(&mut self) -> VmResult<()> {
        self.thread_safepoint()?;
        self.steps = self
            .steps
            .checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("encoding work overflow".into()))?;
        if self
            .config
            .max_steps
            .is_some_and(|limit| self.steps > limit)
        {
            return Err(Error::ResourceLimit("encoding work budget".into()).into());
        }
        Ok(())
    }
    fn enc_virtual(
        &mut self,
        receiver: ObjectRef,
        owner: &str,
        name: &str,
        params: Vec<TypeSig>,
        ret: TypeSig,
        args: &[Value],
    ) -> VmResult<Value> {
        self.enc_tick()?;
        self.linq_interface(
            Value::Object(receiver),
            owner,
            vec![],
            name,
            params,
            ret,
            args,
        )?
        .ok_or_else(|| invalid("encoding callback returned void").into())
    }
    fn enc_void(&mut self, receiver: ObjectRef, owner: &str, name: &str) -> VmResult<()> {
        self.enc_tick()?;
        self.linq_interface(
            Value::Object(receiver),
            owner,
            vec![],
            name,
            vec![],
            TypeSig::Void,
            &[],
        )?;
        Ok(())
    }
    fn enc_state(&mut self, encoding: ObjectRef, encoder: bool) -> Result<ObjectRef> {
        self.enc_ensure_descriptor(encoding)?;
        if matches!(self.enc_field(encoding, KIND)?, Value::Null) {
            return Err(Error::Unsupported(
                "guest Encoding base implementation without a supported descriptor".into(),
            ));
        }
        let ty = self.builtin_type(if encoder {
            "System.Text.EncoderNLS"
        } else {
            "System.Text.DecoderNLS"
        });
        let o = self.new_object(&ty)?;
        self.enc_set(o, KIND, self.enc_field(encoding, KIND)?)?;
        self.enc_set(
            o,
            FALLBACK,
            self.enc_field(
                encoding,
                if encoder {
                    ENCODE_FALLBACK
                } else {
                    DECODE_FALLBACK
                },
            )?,
        )?;
        Ok(o)
    }
}
