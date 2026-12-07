//! Synchronous text adapters over the actual managed Stream virtual contract.
//! All persistent buffers are traced; local handles are explicitly rooted across
//! callbacks. Guest exceptions keep their Trap identity, including dispose paths.
use super::*;

const READ_BYTES: u32 = 0xfe10_0017;
const BYTE_LENGTH: u32 = 0xfe10_0018;
const BYTE_POSITION: u32 = 0xfe10_0019;
const BLOCKED: u32 = 0xfe10_001a;
const ENCODING_OBJECT: u32 = 0xfe10_001b;
const ENCODER_PENDING: u32 = 0xfe10_001c;

fn encoded_length(encoding: Encoding, units: &[u16]) -> Result<usize> {
    if matches!(encoding.kind, 3 | 6 | 7) { return Ok(units.len()); }
    let mut size = 0usize;
    for scalar in char::decode_utf16(units.iter().copied()) {
        let value = match scalar {
            Ok(value) => value,
            Err(_) if encoding.strict => return Err(managed("System.Text.EncoderFallbackException", "unpaired UTF-16 surrogate")),
            Err(_) => '\u{fffd}',
        };
        let width = match encoding.kind {
            0 => value.len_utf8(),
            1 | 2 => value.len_utf16() * 2,
            4 | 5 => 4,
            _ => return Err(Error::Unsupported("text encoding".into())),
        };
        size = size.checked_add(width).ok_or_else(|| Error::ResourceLimit("text encoded size overflow".into()))?;
    }
    Ok(size)
}

impl Runtime {
    fn io_text_work(&mut self, count: usize) -> VmResult<()> {
        self.steps = self.steps.checked_add(count as u64).ok_or_else(|| {
            Error::ResourceLimit("text stream work counter overflow".into())
        })?;
        if self.config.max_steps.is_some_and(|limit| self.steps > limit) {
            return Err(Error::ResourceLimit("text stream work budget".into()).into());
        }
        self.thread_safepoint()?;
        Ok(())
    }

    fn io_text_array(&mut self, element: u32, size: usize) -> Result<ObjectRef> {
        let ty = TypeHandle::builtin(element);
        self.heap.check_array_allocation_for_type(&ty, size, 1, &Value::I32(0))?;
        let mut values = Vec::new();
        values.try_reserve_exact(size)
            .map_err(|_| Error::ResourceLimit("text stream buffer allocation".into()))?;
        values.resize(size, Value::I32(0));
        self.make_array(ty, values)
    }

    fn io_text_stream_call(
        &mut self, stream: ObjectRef, method: &str, parameters: &[TypeHandle],
        returned: TypeHandle, arguments: &[Value],
    ) -> VmResult<Option<Value>> {
        self.io_text_work(1)?;
        let owner = self.builtin_type("System.IO.Stream");
        self.async_interface_call(Value::Object(stream), owner, method, parameters, returned, arguments)
    }

    fn io_text_property(&mut self, stream: ObjectRef, method: &str, returned: u32) -> VmResult<Value> {
        self.io_text_stream_call(stream, method, &[], TypeHandle::builtin(returned), &[])?
            .ok_or_else(|| invalid("Stream property returned void").into())
    }

    fn io_text_write_endpoint(&mut self, stream: ObjectRef, bytes: &[u8]) -> VmResult<()> {
        if bytes.is_empty() { return Ok(()); }
        self.io_text_work(bytes.len())?;
        let array = self.io_text_array(5, bytes.len())?;
        let _root = self.heap.root(array)?;
        self.io_write_array(array, 0, bytes)?;
        let mut ty = self.builtin_type("System.ReadOnlySpan`1");
        ty.generic_args.push(TypeHandle::builtin(5));
        let span = self.span_from_array(&ty, Value::Object(array), 0, None)?;
        self.io_text_stream_call(stream, "Write", &[ty], TypeHandle::builtin(1), &[span])?;
        Ok(())
    }

    fn io_text_signature(&mut self, e: &ExternalMethod, args: &[Value], writing: bool) -> VmResult<Vec<String>> {
        if !e.signature.has_this || e.signature.explicit_this || e.signature.generic_arity != 0
            || e.signature.calling_convention != 0 || e.signature.sentinel.is_some()
            || !e.owner.generic_args.is_empty() || args.len() != e.signature.params.len() + 1 {
            return Err(unsupported(e));
        }
        let private = e.assembly == usize::MAX && e.method_token.is_none()
            && e.method_args.len() == e.signature.params.len() + 1
            && e.signature.params.iter().enumerate().all(|(i, p)| *p == TypeSig::MVar(i as u32))
            && e.signature.return_type == TypeSig::MVar(e.signature.params.len() as u32);
        if !private && (!e.method_args.is_empty() || !e.signature.params.iter()
            .chain(std::iter::once(&e.signature.return_type))
            .all(|s| self.linq_signature_type_kind(e, s, 0))) {
            return Err(unsupported(e));
        }
        fn canonical(vm: &Runtime, ty: &TypeHandle) -> bool {
            if let Some((element, _)) = vm.array_types.get(ty) { return canonical(vm, element); }
            if let Some((element, _)) = vm.compound_elements.get(ty) { return canonical(vm, element); }
            ty.is_builtin() && ty.generic_args.iter().all(|t| canonical(vm, t))
        }
        let mut p = Vec::new();
        for sig in e.signature.params.iter().chain(std::iter::once(&e.signature.return_type)) {
            let ty = self.resolve_sig(e.assembly, sig, &[], &e.method_args)?;
            if !canonical(self, &ty) { return Err(unsupported(e)); }
            p.push(self.type_name(&ty)?);
        }
        let ret = p.pop().unwrap();
        let names: Vec<&str> = p.iter().map(String::as_str).collect();
        let owner = self.base_type_name(&e.owner)?;
        let own = if writing { "System.IO.StreamWriter" } else { "System.IO.StreamReader" };
        let base = if writing { "System.IO.TextWriter" } else { "System.IO.TextReader" };
        if owner != own && owner != base && !(owner == "System.IDisposable" && e.name == "Dispose") {
            return Err(unsupported(e));
        }
        let expected = match (e.name.as_str(), names.as_slice()) {
            (".ctor", p) if owner == own && if writing {
                matches!(p,
                    ["System.IO.Stream"] | ["System.IO.Stream", "System.Text.Encoding"]
                    | ["System.IO.Stream", "System.Text.Encoding", "System.Int32"]
                    | ["System.IO.Stream", "System.Text.Encoding", "System.Int32", "System.Boolean"]
                    | ["System.String"] | ["System.String", "System.Boolean"]
                    | ["System.String", "System.Boolean", "System.Text.Encoding"]
                    | ["System.String", "System.Boolean", "System.Text.Encoding", "System.Int32"])
            } else {
                matches!(p,
                    ["System.IO.Stream"] | ["System.IO.Stream", "System.Boolean"]
                    | ["System.IO.Stream", "System.Text.Encoding"]
                    | ["System.IO.Stream", "System.Text.Encoding", "System.Boolean"]
                    | ["System.IO.Stream", "System.Text.Encoding", "System.Boolean", "System.Int32"]
                    | ["System.IO.Stream", "System.Text.Encoding", "System.Boolean", "System.Int32", "System.Boolean"]
                    | ["System.String"] | ["System.String", "System.Boolean"]
                    | ["System.String", "System.Text.Encoding"]
                    | ["System.String", "System.Text.Encoding", "System.Boolean"]
                    | ["System.String", "System.Text.Encoding", "System.Boolean", "System.Int32"])
            } => "System.Void",
            ("Close" | "Dispose", []) | ("Dispose", ["System.Boolean"]) => "System.Void",
            ("get_BaseStream", []) if owner == own => "System.IO.Stream",
            ("get_Encoding", []) if writing => "System.Text.Encoding",
            ("get_CurrentEncoding", []) if !writing && owner == own => "System.Text.Encoding",
            ("get_AutoFlush", []) if writing && owner == own => "System.Boolean",
            ("set_AutoFlush", ["System.Boolean"]) if writing && owner == own => "System.Void",
            ("get_NewLine", []) if writing => "System.String",
            ("set_NewLine", ["System.String"]) if writing => "System.Void",
            ("Flush", []) if writing => "System.Void",
            ("Write" | "WriteLine", ["System.String"] | ["System.Char"] | ["System.Char[]"]
                | ["System.Char[]", "System.Int32", "System.Int32"]) if writing => "System.Void",
            ("WriteLine", []) if writing => "System.Void",
            ("get_EndOfStream", []) if !writing && owner == own => "System.Boolean",
            ("Read" | "Peek", []) if !writing => "System.Int32",
            ("ReadLine" | "ReadToEnd", []) if !writing => "System.String",
            ("Read" | "ReadBlock", ["System.Char[]", "System.Int32", "System.Int32"]) if !writing => "System.Int32",
            ("DiscardBufferedData", []) if !writing && owner == own => "System.Void",
            _ => return Err(unsupported(e)),
        };
        let erased = e.assembly == usize::MAX && e.method_token.is_none()
            && ret == "System.Object" && expected == "System.Text.Encoding";
        if ret != expected && !erased { return Err(unsupported(e)); }
        Ok(p)
    }

    pub(super) fn io_text_call(&mut self, e: &ExternalMethod, args: &[Value], object: ObjectRef, writing: bool)
        -> VmResult<Option<Value>> {
        let p = self.io_text_signature(e, args, writing)?;
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(args);
        let result = if e.name == ".ctor" {
            self.io_text_constructor(args, object, writing, &p)
        } else if writing {
            self.text_writer_call(e, args, object, &p)
        } else {
            self.text_reader_call(e, args, object)
        };
        self.transient_roots.truncate(mark);
        result
    }

    pub(super) fn io_text_constructor(&mut self, args: &[Value], object: ObjectRef, writing: bool, p: &[String])
        -> VmResult<Option<Value>> {
        let path_based = p[0] == "System.String";
        let mut index = 2;
        let mut append = false;
        if writing && path_based && p.get(index - 1).map(String::as_str) == Some("System.Boolean") {
            append = args[index].as_i32()? != 0; index += 1;
        }
        let mut encoding = if writing { Encoding { strict: true, ..Encoding::default() } }
            else { Encoding { preamble: true, ..Encoding::default() } };
        let mut encoding_value = Value::Null;
        if p.get(index - 1).map(String::as_str) == Some("System.Text.Encoding") {
            if !matches!(args[index], Value::Null) {
                encoding = self.io_encoding(&args[index])?;
                encoding_value = args[index].clone();
            }
            index += 1;
        }
        let mut detect = true;
        if !writing && p.get(index - 1).map(String::as_str) == Some("System.Boolean") {
            detect = args[index].as_i32()? != 0; index += 1;
        }
        let mut capacity = 1024;
        if p.get(index - 1).map(String::as_str) == Some("System.Int32") {
            capacity = args[index].as_i32()?; index += 1;
            if capacity == -1 { capacity = 1024; }
        }
        let leave_open = !path_based && p.get(index - 1).map(String::as_str) == Some("System.Boolean")
            && args[index].as_i32()? != 0;
        let stream = if path_based {
            if capacity <= 0 { return Err(range("bufferSize must be positive").into()); }
            let path = self.io_path(&args[1])?;
            let resource = self.io_open_file(&path,
                if writing { if append { 6 } else { 2 } } else { 3 },
                if writing { 2 } else { 1 }, 1)?;
            let ty = self.builtin_type("System.IO.FileStream");
            let stream = self.new_object(&ty)?;
            self.io_attach_file(stream, resource)?;
            stream
        } else {
            if matches!(args[1], Value::Null) { return Err(null_argument("stream is null").into()); }
            let stream = args[1].as_object()?;
            let actual = self.object_type_data(self.heap.get(stream)?);
            let stream_ty = self.builtin_type("System.IO.Stream");
            if !self.type_assignable(&actual, &stream_ty)? {
                return Err(argument("endpoint must derive from Stream").into());
            }
            stream
        };
        let _stream_root = self.heap.root(stream)?;
        let result = (|| {
            if self.io_text_property(stream, if writing { "get_CanWrite" } else { "get_CanRead" }, 2)?.as_i32()? == 0 {
                return Err(argument("stream does not support the required access").into());
            }
            if capacity <= 0 { return Err(range("bufferSize must be positive").into()); }
            let capacity = capacity.max(128) as usize;
            self.io_text_work(capacity)?;
            // Preflight both buffers before constructing either one. These are
            // actual managed arrays, so the live/payload charge remains enforced.
            let char_capacity = capacity + usize::from(!writing);
            self.heap.check_array_allocation_for_type(&TypeHandle::builtin(3), char_capacity, 1, &Value::I32(0))?;
            if !writing {
                self.heap.check_array_allocation_for_type(&TypeHandle::builtin(5), capacity, 1, &Value::I32(0))?;
            }
            self.io_set_field(object, BUFFER, Value::Object(stream))?;
            let text = self.io_text_array(3, char_capacity)?;
            self.io_set_field(object, TEXT, Value::Object(text))?;
            if !writing {
                let bytes = self.io_text_array(5, capacity)?;
                self.io_set_field(object, READ_BYTES, Value::Object(bytes))?;
            }
            let pending = self.io_text_array(5, 0)?;
            self.io_set_field(object, PENDING, Value::Object(pending))?;
            if matches!(encoding_value, Value::Null) {
                encoding_value = Value::Object(self.io_encoding_object(encoding)?);
            }
            self.io_set_field(object, ENCODING_OBJECT, encoding_value)?;
            self.io_set_encoding(object, encoding)?;
            let newline = Value::Object(self.string(crate::runtime::environment::newline(self))?);
            self.io_set_field(object, NEW_LINE, newline)?;
            for (token, value) in [
                (POSITION, 0), (LENGTH, 0), (CAPACITY, capacity as i64),
                (BYTE_LENGTH, 0), (BYTE_POSITION, 0), (ENCODER_PENDING, -1),
            ] { self.io_set_field(object, token, Value::I64(value))?; }
            for (token, flag) in [
                (OPEN, true), (FIRST_READ, !encoding.prefix().is_empty()),
                (DETECT_BOM, detect), (END_OF_STREAM, false), (LEAVE_OPEN, leave_open),
                (AUTO_FLUSH, false), (PREFIX_WRITTEN, false), (BLOCKED, false),
            ] { self.io_set_field(object, token, Value::I32(i32::from(flag)))?; }
            if writing && self.io_text_property(stream, "get_CanSeek", 2)?.as_i32()? != 0
                && self.io_text_property(stream, "get_Position", 10)?.as_i64()? > 0 {
                self.io_set_field(object, PREFIX_WRITTEN, Value::I32(1))?;
            }
            Ok(None)
        })();
        if result.is_err() && path_based { self.io_state.files.remove(&stream); }
        result
    }

    fn io_text_units(&self, object: ObjectRef, start: usize, count: usize) -> Result<Vec<u16>> {
        let array = self.io_field(object, TEXT)?.as_object()?;
        match self.heap.get(array)? {
            ObjectData::Array { elements, .. } if start <= elements.len() && count <= elements.len() - start => {
                elements.slice_vec(start..start + count)?.into_iter().map(|v| Ok(v.as_i32()? as u16)).collect()
            }
            _ => Err(invalid("text character buffer bounds")),
        }
    }

    fn io_text_store_units(&mut self, object: ObjectRef, start: usize, units: &[u16]) -> Result<()> {
        let array = self.io_field(object, TEXT)?.as_object()?;
        match self.heap.get_mut(array)? {
            ObjectData::Array { elements, .. } if start <= elements.len() && units.len() <= elements.len() - start => {
                for (k, from) in units.iter().enumerate() {
                    elements.set(start + k, Value::I32(i32::from(*from)))?;
                }
                Ok(())
            }
            _ => Err(invalid("text character buffer bounds")),
        }
    }

    fn io_reader_decode(&mut self, object: ObjectRef, bytes: &[u8], eof: bool) -> VmResult<usize> {
        let encoding = self.io_encoding(&Value::Object(object))?;
        let mut pending = self.io_bytes(&self.io_field(object, PENDING)?)?;
        self.io_text_work(bytes.len())?;
        let size = pending.len().checked_add(bytes.len())
            .ok_or_else(|| Error::ResourceLimit("text decoder input size overflow".into()))?;
        self.heap.check_array_allocation_for_type(&TypeHandle::builtin(5), size, 1, &Value::I32(0))?;
        pending.try_reserve_exact(bytes.len())
            .map_err(|_| Error::ResourceLimit("text decoder staging allocation".into()))?;
        pending.extend_from_slice(bytes);
        let usable = if eof { pending.len() } else { complete_encoding_prefix(&pending, encoding.kind) };
        let decoded = encoding.decode(&pending[..usable], false);
        // A failed decoder conversion has consumed that callback's byte buffer;
        // a later Read resumes from the endpoint and retained partial scalar.
        let rest = if decoded.is_ok() { &pending[usable..] } else { &[] };
        let array = self.io_text_array(5, rest.len())?;
        self.io_write_array(array, 0, rest)?;
        self.io_set_field(object, PENDING, Value::Object(array))?;
        let units = decoded?;
        self.io_text_store_units(object, 0, &units)?;
        // A recursive callback may already have published characters. Preserve
        // its index/length just as the underlying shared managed buffer does.
        let prior = self.io_field(object, LENGTH)?.as_i64()? as usize;
        let length = prior.checked_add(units.len()).ok_or_else(|| invalid("text character count overflow"))?;
        let capacity = self.io_field(object, CAPACITY)?.as_i64()? as usize + 1;
        if length > capacity { return Err(invalid("reentrant text character buffer overflow").into()); }
        self.io_set_field(object, LENGTH, Value::I64(length as i64))?;
        Ok(length)
    }

    fn io_reader_buffer(&mut self, object: ObjectRef) -> VmResult<usize> {
        self.io_set_field(object, POSITION, Value::I64(0))?;
        self.io_set_field(object, LENGTH, Value::I64(0))?;
        if self.io_field(object, FIRST_READ)?.as_i32()? == 0 {
            self.io_set_field(object, BYTE_LENGTH, Value::I64(0))?;
        }
        let stream = self.io_field(object, BUFFER)?.as_object()?;
        let capacity = self.io_field(object, CAPACITY)?.as_i64()? as usize;
        let array = self.io_field(object, READ_BYTES)?;
        let ty = self.compound_type(TypeHandle::builtin(5), CompoundTypeKind::Vector)?;
        loop {
            let checking = self.io_field(object, FIRST_READ)?.as_i32()? != 0;
            let start = if checking { self.io_field(object, BYTE_POSITION)?.as_i64()? as usize } else { 0 };
            if start > capacity { return Err(invalid("preamble position exceeds text buffer").into()); }
            let count = capacity - start;
            let read = self.io_text_stream_call(stream, "Read", &[ty.clone(), TypeHandle::builtin(8), TypeHandle::builtin(8)],
                TypeHandle::builtin(8), &[array.clone(), Value::I32(start as i32), Value::I32(count as i32)])?
                .ok_or_else(|| invalid("Stream.Read returned void"))?.as_i32()?;
            if read < 0 || read as usize > count {
                return Err(managed("System.IO.IOException", "Stream.Read returned an invalid byte count").into());
            }
            let n = read as usize;
            self.io_text_work(n + 1)?;
            // A recursive read can complete the preamble while this callback
            // is suspended. Do not append its consumed byte count to this read.
            let checking = self.io_field(object, FIRST_READ)?.as_i32()? != 0;
            if n == 0 {
                let byte_len = if checking { self.io_field(object, BYTE_LENGTH)?.as_i64()? as usize } else { 0 };
                let data = self.io_bytes(&array)?;
                self.io_set_field(object, FIRST_READ, Value::I32(0))?;
                self.io_set_field(object, BYTE_LENGTH, Value::I64(0))?;
                self.io_set_field(object, BYTE_POSITION, Value::I64(0))?;
                self.io_set_field(object, BLOCKED, Value::I32(1))?;
                return self.io_reader_decode(object, &data[..byte_len], true);
            }
            let mut length = if checking { self.io_field(object, BYTE_LENGTH)?.as_i64()? as usize + n } else { n };
            if length > capacity { return Err(invalid("reentrant text byte buffer overflow").into()); }
            self.io_set_field(object, BYTE_LENGTH, Value::I64(length as i64))?;
            self.io_set_field(object, BLOCKED, Value::I32(i32::from(length < capacity)))?;
            let mut data = self.io_bytes(&array)?;
            let mut skip = 0;
            if self.io_field(object, FIRST_READ)?.as_i32()? != 0 {
                let encoding = self.io_encoding(&Value::Object(object))?;
                let prefix = encoding.prefix();
                let mut position = self.io_field(object, BYTE_POSITION)?.as_i64()? as usize;
                while position < length && position < prefix.len() && data[position] == prefix[position] { position += 1; }
                if position < prefix.len() && position == length {
                    self.io_set_field(object, BYTE_POSITION, Value::I64(position as i64))?;
                    continue;
                }
                self.io_set_field(object, FIRST_READ, Value::I32(0))?;
                self.io_set_field(object, BYTE_POSITION, Value::I64(0))?;
                if position == prefix.len() {
                    skip = prefix.len();
                    self.io_set_field(object, DETECT_BOM, Value::I32(0))?;
                }
            }
            if skip == 0 && self.io_field(object, DETECT_BOM)?.as_i32()? != 0 && length >= 2 {
                self.io_set_field(object, DETECT_BOM, Value::I32(0))?;
                let detected = if data[..2] == [0xfe, 0xff] { Some((2, 2)) }
                    else if data[..2] == [0xff, 0xfe] {
                        Some(if length >= 4 && data[2..4] == [0, 0] { (4, 4) } else { (1, 2) })
                    } else if length >= 3 && data[..3] == [0xef, 0xbb, 0xbf] { Some((0, 3)) }
                    else if length >= 4 && data[..4] == [0, 0, 0xfe, 0xff] { Some((5, 4)) }
                    else { None };
                if let Some((kind, consumed)) = detected {
                    let encoding = Encoding { kind, preamble: true, strict: false };
                    self.io_set_encoding(object, encoding)?;
                    let value = Value::Object(self.io_encoding_object(encoding)?);
                    self.io_set_field(object, ENCODING_OBJECT, value)?;
                    skip = consumed;
                } else if length == 2 {
                    self.io_set_field(object, DETECT_BOM, Value::I32(1))?;
                }
            }
            if skip != 0 {
                data.copy_within(skip..length, 0);
                length -= skip;
                self.io_write_array(array.as_object()?, 0, &data[..length])?;
                self.io_set_field(object, BYTE_LENGTH, Value::I64(length as i64))?;
            }
            let chars = self.io_reader_decode(object, &data[..length], false)?;
            if chars != 0 { return Ok(chars); }
        }
    }

    fn io_reader_fill(&mut self, object: ObjectRef) -> VmResult<bool> {
        if self.io_field(object, OPEN)?.as_i32()? == 0 { return Err(disposed().into()); }
        let position = self.io_field(object, POSITION)?.as_i64()?;
        let length = self.io_field(object, LENGTH)?.as_i64()?;
        if position < length { Ok(true) } else { Ok(self.io_reader_buffer(object)? != 0) }
    }

    fn io_reader_character(&mut self, object: ObjectRef, consume: bool) -> VmResult<Option<u16>> {
        if !self.io_reader_fill(object)? { return Ok(None); }
        let pos = self.io_field(object, POSITION)?.as_i64()? as usize;
        let unit = self.io_text_units(object, pos, 1)?[0];
        if consume { self.io_set_field(object, POSITION, Value::I64((pos + 1) as i64))?; }
        Ok(Some(unit))
    }

    fn io_char_buffer(&self, buffer: &Value, offset: &Value, count: &Value) -> Result<(ObjectRef, usize, usize)> {
        if matches!(buffer, Value::Null) { return Err(null_argument("buffer is null")); }
        let object = buffer.as_object()?;
        let offset = nonnegative(offset)?;
        let count = nonnegative(count)?;
        match self.heap.get(object)? {
            ObjectData::Array { element_type, lengths, lower_bounds, elements }
                if *element_type == TypeHandle::builtin(3) && lengths.len() == 1 && lower_bounds == &[0] => {
                if offset > elements.len() || count > elements.len() - offset {
                    return Err(argument("offset and count exceed character buffer length"));
                }
                Ok((object, offset, count))
            }
            _ => Err(argument("expected a character array")),
        }
    }

    fn io_text_append(&mut self, into: &mut Vec<u16>, units: &[u16]) -> VmResult<()> {
        let length = into.len().checked_add(units.len()).ok_or_else(|| Error::ResourceLimit("text result size overflow".into()))?;
        self.heap.check_string_allocation(length)?;
        self.io_text_work(units.len())?;
        into.try_reserve(units.len()).map_err(|_| Error::ResourceLimit("text result allocation".into()))?;
        into.extend_from_slice(units);
        Ok(())
    }

    fn text_reader_call(&mut self, e: &ExternalMethod, args: &[Value], object: ObjectRef) -> VmResult<Option<Value>> {
        if matches!(e.name.as_str(), "Close" | "Dispose") {
            let disposing = args.len() == 1 || args[1].as_i32()? != 0;
            let result = if disposing && self.io_field(object, OPEN)?.as_i32()? != 0
                && self.io_field(object, LEAVE_OPEN)?.as_i32()? == 0 {
                let stream = self.io_field(object, BUFFER)?.as_object()?;
                self.io_text_stream_call(stream, "Close", &[], TypeHandle::builtin(1), &[]).map(|_| ())
            } else { Ok(()) };
            // Dispose cleanup is a finally even when the endpoint Close throws.
            if disposing {
                self.io_set_field(object, OPEN, Value::I32(0))?;
                self.io_set_field(object, POSITION, Value::I64(0))?;
                self.io_set_field(object, LENGTH, Value::I64(0))?;
            }
            result?;
            return Ok(None);
        }
        match e.name.as_str() {
            "get_BaseStream" => return Ok(Some(self.io_field(object, BUFFER)?)),
            "get_CurrentEncoding" => return Ok(Some(self.io_field(object, ENCODING_OBJECT)?)),
            _ => {}
        }
        if self.io_field(object, OPEN)?.as_i32()? == 0 { return Err(disposed().into()); }
        match (e.name.as_str(), args.len()) {
            ("get_EndOfStream", 1) => Ok(boolean(!self.io_reader_fill(object)?)),
            ("Peek" | "Read", 1) => Ok(Some(Value::I32(self.io_reader_character(object, e.name == "Read")?.map_or(-1, i32::from)))),
            ("ReadLine", 1) => {
                let mut units = Vec::new();
                while let Some(c) = self.io_reader_character(object, true)? {
                    if c == 10 || c == 13 {
                        if c == 13 && self.io_reader_character(object, false)? == Some(10) { self.io_reader_character(object, true)?; }
                        return Ok(Some(Value::Object(self.string_utf16(units)?)));
                    }
                    self.io_text_append(&mut units, &[c])?;
                }
                if units.is_empty() { Ok(Some(Value::Null)) } else { Ok(Some(Value::Object(self.string_utf16(units)?))) }
            }
            ("ReadToEnd", 1) => {
                let mut units = Vec::new();
                while self.io_reader_fill(object)? {
                    let position = self.io_field(object, POSITION)?.as_i64()? as usize;
                    let length = self.io_field(object, LENGTH)?.as_i64()? as usize;
                    let part = self.io_text_units(object, position, length - position)?;
                    self.io_text_append(&mut units, &part)?;
                    self.io_set_field(object, POSITION, Value::I64(length as i64))?;
                }
                Ok(Some(Value::Object(self.string_utf16(units)?)))
            }
            ("Read" | "ReadBlock", 4) => {
                let (buffer, offset, count) = self.io_char_buffer(&args[1], &args[2], &args[3])?;
                let mut copied = 0;
                while copied < count && self.io_reader_fill(object)? {
                    let position = self.io_field(object, POSITION)?.as_i64()? as usize;
                    let length = self.io_field(object, LENGTH)?.as_i64()? as usize;
                    let n = (length - position).min(count - copied);
                    let part = self.io_text_units(object, position, n)?;
                    self.io_text_work(n)?;
                    if let ObjectData::Array { elements, .. } = self.heap.get_mut(buffer)? {
                        for (k, unit) in part.into_iter().take(n).enumerate() { elements.set(offset + copied + k, Value::I32(i32::from(unit)))?; }
                    }
                    copied += n;
                    self.io_set_field(object, POSITION, Value::I64((position + n) as i64))?;
                    if e.name == "Read" && self.io_field(object, BLOCKED)?.as_i32()? != 0 { break; }
                }
                Ok(Some(Value::I32(copied as i32)))
            }
            ("DiscardBufferedData", 1) => {
                let pending = self.io_text_array(5, 0)?;
                self.io_set_field(object, PENDING, Value::Object(pending))?;
                for token in [POSITION, LENGTH, BYTE_LENGTH] { self.io_set_field(object, token, Value::I64(0))?; }
                self.io_set_field(object, BLOCKED, Value::I32(0))?;
                Ok(None)
            }
            _ => Err(unsupported(e)),
        }
    }

    fn io_writer_flush(&mut self, object: ObjectRef, flush_stream: bool, flush_encoder: bool) -> VmResult<()> {
        if self.io_field(object, OPEN)?.as_i32()? == 0 { return Err(disposed().into()); }
        let position = self.io_field(object, POSITION)?.as_i64()? as usize;
        if position == 0 && !flush_stream && !flush_encoder { return Ok(()); }
        let stream = self.io_field(object, BUFFER)?.as_object()?;
        let encoding = self.io_encoding(&Value::Object(object))?;
        if self.io_field(object, PREFIX_WRITTEN)?.as_i32()? == 0 {
            self.io_set_field(object, PREFIX_WRITTEN, Value::I32(1))?;
            self.io_text_write_endpoint(stream, encoding.prefix())?;
        }
        // Preamble callbacks may append to the same writer. Read the live
        // character count only after that callback, before running the encoder.
        let position = self.io_field(object, POSITION)?.as_i64()? as usize;
        let mut units = Vec::new();
        let prior = self.io_field(object, ENCODER_PENDING)?.as_i64()?;
        if prior >= 0 { units.push(prior as u16); }
        units.extend(self.io_text_units(object, 0, position)?);
        self.io_text_work(units.len())?;
        let pending = !flush_encoder && units.last().is_some_and(|u| (0xd800..=0xdbff).contains(u));
        let count = units.len() - usize::from(pending);
        let byte_count = encoded_length(encoding, &units[..count])?;
        if byte_count != 0 {
            self.heap.check_array_allocation_for_type(&TypeHandle::builtin(5), byte_count, 1, &Value::I32(0))?;
        }
        let bytes = encoding.encode(&units[..count])?;
        self.io_set_field(object, ENCODER_PENDING, Value::I64(if pending { i64::from(units[count]) } else { -1 }))?;
        self.io_set_field(object, POSITION, Value::I64(0))?;
        self.io_text_write_endpoint(stream, &bytes)?;
        if flush_stream { self.io_text_stream_call(stream, "Flush", &[], TypeHandle::builtin(1), &[])?; }
        Ok(())
    }

    fn io_writer_units(&mut self, object: ObjectRef, units: &[u16]) -> VmResult<()> {
        let capacity = self.io_field(object, CAPACITY)?.as_i64()? as usize;
        let mut at = 0;
        while at < units.len() {
            let mut position = self.io_field(object, POSITION)?.as_i64()? as usize;
            if position == capacity {
                self.io_writer_flush(object, false, false)?;
                position = self.io_field(object, POSITION)?.as_i64()? as usize;
            }
            if position >= capacity { return Err(invalid("reentrant writer exhausted buffer").into()); }
            let take = (capacity - position).min(units.len() - at);
            self.io_text_work(take)?;
            self.io_text_store_units(object, position, &units[at..at + take])?;
            self.io_set_field(object, POSITION, Value::I64((position + take) as i64))?;
            at += take;
        }
        Ok(())
    }

    fn text_writer_call(&mut self, e: &ExternalMethod, args: &[Value], object: ObjectRef, p: &[String]) -> VmResult<Option<Value>> {
        if matches!(e.name.as_str(), "Close" | "Dispose") {
            if self.io_field(object, OPEN)?.as_i32()? == 0 { return Ok(None); }
            let disposing = args.len() == 1 || args[1].as_i32()? != 0;
            if !disposing { return Ok(None); }
            let result = self.io_writer_flush(object, true, true);
            let _error_root = match &result { Err(Trap::Exception(object)) => Some(self.heap.root(*object)?), _ => None };
            if self.io_field(object, LEAVE_OPEN)?.as_i32()? == 0 {
                let stream = self.io_field(object, BUFFER)?.as_object()?;
                let close = self.io_text_stream_call(stream, "Close", &[], TypeHandle::builtin(1), &[]);
                self.io_set_field(object, OPEN, Value::I32(0))?;
                self.io_set_field(object, POSITION, Value::I64(0))?;
                // The Close in the finally replaces any pending flush failure.
                close?;
            }
            result?;
            return Ok(None);
        }
        match e.name.as_str() {
            "get_BaseStream" => return Ok(Some(self.io_field(object, BUFFER)?)),
            "get_Encoding" => return Ok(Some(self.io_field(object, ENCODING_OBJECT)?)),
            "get_AutoFlush" => return Ok(Some(self.io_field(object, AUTO_FLUSH)?)),
            "get_NewLine" => return Ok(Some(self.io_field(object, NEW_LINE)?)),
            "set_NewLine" => {
                let value = if matches!(args[1], Value::Null) { Value::Object(self.string(crate::runtime::environment::newline(self))?) }
                    else { self.string_value(&args[1])?; args[1].clone() };
                self.io_set_field(object, NEW_LINE, value)?;
                return Ok(None);
            }
            _ => {}
        }
        if self.io_field(object, OPEN)?.as_i32()? == 0 { return Err(disposed().into()); }
        match e.name.as_str() {
            "Flush" => { self.io_writer_flush(object, true, true)?; Ok(None) }
            "set_AutoFlush" => {
                let on = args[1].as_i32()? != 0;
                self.io_set_field(object, AUTO_FLUSH, Value::I32(i32::from(on)))?;
                if on { self.io_writer_flush(object, true, false)?; }
                Ok(None)
            }
            "Write" | "WriteLine" => {
                let units = match p.first().map(String::as_str) {
                    None => Vec::new(),
                    Some("System.String") => if matches!(args[1], Value::Null) { Vec::new() } else { self.string_value(&args[1])? },
                    Some("System.Char") => vec![args[1].as_i32()? as u16],
                    Some("System.Char[]") => {
                        if p.len() == 1 && matches!(args[1], Value::Null) { Vec::new() }
                        else {
                            let (array, start, count) = if p.len() == 3 { self.io_char_buffer(&args[1], &args[2], &args[3])? }
                                else {
                                    let n = match self.heap.get(args[1].as_object()?)? { ObjectData::Array { elements, .. } => elements.len(), _ => 0 };
                                    self.io_char_buffer(&args[1], &Value::I32(0), &Value::I32(n as i32))?
                                };
                            match self.heap.get(array)? { ObjectData::Array { elements, .. } => elements.slice_vec(start..start + count)?.into_iter().map(|v| Ok(v.as_i32()? as u16)).collect::<Result<Vec<_>>>()?, _ => unreachable!() }
                        }
                    }
                    _ => return Err(unsupported(e)),
                };
                self.io_writer_units(object, &units)?;
                if e.name == "WriteLine" {
                    let newline = self.string_value(&self.io_field(object, NEW_LINE)?)?;
                    self.io_writer_units(object, &newline)?;
                }
                if self.io_field(object, AUTO_FLUSH)?.as_i32()? != 0 { self.io_writer_flush(object, true, false)?; }
                Ok(None)
            }
            _ => Err(unsupported(e)),
        }
    }
}
