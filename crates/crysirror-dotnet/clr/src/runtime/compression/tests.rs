use super::*;
fn unlimited() -> codec::Limits {
    codec::Limits {
        max_output: 2_000_000,
        max_work: 40_000_000,
    }
}
#[test]
fn dev30_compression_stored_fixed_and_strict_terminator() {
    let stored = b"\x01\x03\x00\xfc\xffabc";
    let result = codec::inflate_raw(stored, unlimited()).unwrap();
    assert_eq!(result.bytes, b"abc");
    assert_eq!(result.consumed, stored.len());
    let result = codec::inflate_raw(&[3, 0, 77, 88], unlimited()).unwrap();
    assert_eq!(result.bytes, b"");
    assert_eq!(result.consumed, 2);
    for cut in 0..stored.len() {
        assert!(codec::inflate_raw(&stored[..cut], unlimited()).is_err());
    }
    for bad in [&b"\x01\x03\x00\xfd\xffabc"[..], &[7][..], &[0x03][..]] {
        assert!(matches!(
            codec::inflate_raw(bad, unlimited()),
            Err(codec::CodecError::InvalidData(_))
        ));
    }
    assert_eq!(codec::crc32(b"123456789"), 0xcbf4_3926);
    assert_eq!(codec::adler32_update(1, b"Wikipedia"), 0x11e6_0398);
}
#[test]
fn dev30_compression_real_matches_window_and_levels() {
    let mut input = b"bounded LZ77 / repeat me / ".repeat(4000);
    input.extend((0..40000).map(|i| (i * 37 + i / 257) as u8));
    for level in 0..=3 {
        let encoded = codec::deflate_raw(&input, level, unlimited()).unwrap();
        let decoded = codec::inflate_raw(&encoded.bytes, unlimited()).unwrap();
        assert_eq!(decoded.bytes, input);
        assert_eq!(decoded.consumed, encoded.bytes.len());
        assert!(encoded.work > 0 && decoded.work > 0);
        if level != 0 {
            assert!(encoded.bytes.len() < input.len() / 10);
        }
    }
}
#[test]
fn dev30_compression_incremental_state_across_every_byte() {
    let expected = b"chunk boundaries and overlapping copies 1234567890".repeat(90);
    let compressed = codec::deflate_raw(&expected, 2, unlimited()).unwrap().bytes;
    let mut decoder = codec::Decoder::new();
    let mut at = 0;
    let mut output = Vec::new();
    loop {
        decoder = codec::Decoder::restore(&decoder.save().unwrap()).unwrap();
        let chunk = decoder.read(7, unlimited()).unwrap();
        output.extend(chunk.bytes);
        if chunk.done {
            break;
        }
        if chunk.need_input {
            decoder.feed(&compressed[at..at + 1]).unwrap();
            at += 1;
        }
    }
    assert_eq!(output, expected);
    assert_eq!(decoder.consumed().unwrap(), compressed.len());
}
#[test]
fn dev30_compression_output_and_cpu_admission_precede_expansion() {
    let encoded = codec::deflate_raw(&vec![b'X'; 200_000], 2, unlimited())
        .unwrap()
        .bytes;
    assert!(encoded.len() < 2000);
    assert!(matches!(
        codec::inflate_raw(
            &encoded,
            codec::Limits {
                max_output: 1024,
                max_work: 10_000_000
            }
        ),
        Err(codec::CodecError::OutputLimit)
    ));
    assert!(matches!(
        codec::inflate_raw(
            &encoded,
            codec::Limits {
                max_output: 500_000,
                max_work: 32
            }
        ),
        Err(codec::CodecError::WorkLimit)
    ));
    assert!(matches!(
        codec::deflate_raw(
            &vec![0; 10000],
            3,
            codec::Limits {
                max_output: 1,
                max_work: 1000000
            }
        ),
        Err(codec::CodecError::OutputLimit)
    ));
}
#[test]
fn dev30_compression_framing_checksums_members_and_truncation() {
    let input = b"framed payload".repeat(100);
    for format in [Format::Raw, Format::Zlib, Format::Gzip] {
        let mut encoder = FrameEncoder::new(format);
        let mut compressed = Vec::new();
        for chunk in input.chunks(73) {
            encoder = FrameEncoder::restore(&encoder.save().unwrap()).unwrap();
            compressed.extend(encoder.write(chunk, 2, unlimited()).unwrap());
        }
        compressed.extend(encoder.flush(unlimited()).unwrap());
        compressed.extend(encoder.finish(unlimited()).unwrap());
        let decode = |data: &[u8], limit: usize| {
            let mut decoder = FrameDecoder::new(format);
            let mut result = Vec::new();
            let mut at = 0;
            loop {
                decoder = FrameDecoder::restore(&decoder.save()?)?;
                let chunk = decoder.read(
                    19,
                    at == data.len(),
                    codec::Limits {
                        max_output: limit,
                        max_work: 10000000,
                    },
                )?;
                result.extend(chunk.bytes);
                if chunk.done {
                    return Ok::<_, codec::CodecError>((result, decoder.consumed));
                }
                if chunk.need_input {
                    let end = (at + 3).min(data.len());
                    decoder.feed(&data[at..end])?;
                    at = end;
                }
            }
        };
        let (result, consumed) = decode(&compressed, 10000).unwrap();
        assert_eq!(result, input);
        assert_eq!(consumed, compressed.len());
        assert!(decode(&compressed[..compressed.len() - 1], 10000).is_err());
        if format != Format::Raw {
            let mut corrupt = compressed.clone();
            let last = corrupt.len() - 1;
            corrupt[last] ^= 1;
            assert!(decode(&corrupt, 10000).is_err());
        }
        if format == Format::Gzip {
            let concat = compressed.repeat(2);
            assert_eq!(decode(&concat, 10000).unwrap().0, input.repeat(2));
            assert!(matches!(
                decode(&concat, input.len() + 1),
                Err(codec::CodecError::OutputLimit)
            ));
        }
    }
}
#[test]
fn dev30_compression_optional_gzip_header_crc_and_reserved_flags() {
    let payload = b"optional header";
    let raw = codec::deflate_raw(payload, 2, unlimited()).unwrap().bytes;
    let mut gzip = vec![
        31,
        139,
        8,
        2 | 4 | 8 | 16,
        0,
        0,
        0,
        0,
        0,
        255,
        3,
        0,
        1,
        2,
        3,
    ];
    gzip.extend(b"name\0comment\0");
    gzip.extend((codec::crc32(&gzip) as u16).to_le_bytes());
    gzip.extend(raw);
    gzip.extend(codec::crc32(payload).to_le_bytes());
    gzip.extend((payload.len() as u32).to_le_bytes());
    let mut decoder = FrameDecoder::new(Format::Gzip);
    decoder.feed(&gzip).unwrap();
    assert_eq!(
        decoder.read(1000, true, unlimited()).unwrap().bytes,
        payload
    );
    gzip[3] |= 0x80;
    let mut decoder = FrameDecoder::new(Format::Gzip);
    decoder.feed(&gzip).unwrap();
    assert!(decoder.read(1000, true, unlimited()).is_err());
}

#[test]
fn dev30_compression_rejects_invalid_huffman_alphabets_and_backreferences() {
    // Independent bit construction follows RFC1951 field order; it does not
    // call the compressor or reuse the decoder's Huffman table construction.
    fn bits(fields: &[(u32, u8)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut at = 0;
        for &(value, count) in fields {
            for i in 0..count {
                if at % 8 == 0 {
                    out.push(0);
                }
                let last = out.len() - 1;
                out[last] |= (((value >> i) & 1) as u8) << (at % 8);
                at += 1;
            }
        }
        out
    }
    let vectors = [
        // Dynamic code-length alphabet: four 1-bit codes oversubscribe.
        bits(&[
            (5, 3),
            (0, 5),
            (0, 5),
            (0, 4),
            (1, 3),
            (1, 3),
            (1, 3),
            (1, 3),
        ]),
        // Dynamic code-length alphabet: a lone 2-bit code is incomplete.
        bits(&[
            (5, 3),
            (0, 5),
            (0, 5),
            (0, 4),
            (2, 3),
            (0, 3),
            (0, 3),
            (0, 3),
        ]),
        // Fixed alphabet reserved literal 286 (canonical code 11000110).
        bits(&[(3, 3), (0x63, 8)]),
        // Length 3, distance 1 before any window bytes were produced.
        bits(&[(3, 3), (0x40, 7), (0, 5)]),
        // Reserved fixed distance code 30 after length symbol 257.
        bits(&[(3, 3), (0x40, 7), (15, 5)]),
    ];
    for encoded in vectors {
        assert!(
            matches!(
                codec::inflate_raw(&encoded, unlimited()),
                Err(codec::CodecError::InvalidData(_))
            ),
            "{encoded:?}"
        );
    }
}

fn memory(vm: &mut Runtime, input: &[u8]) -> Value {
    let ty = vm.builtin_type("System.IO.MemoryStream");
    let value = Value::Object(
        vm.heap
            .allocate(ObjectData::Instance {
                ty: ty.clone(),
                fields: crate::value::FieldMap::new(),
            })
            .unwrap(),
    );
    vm.transient_roots.push(value.clone());
    let array = bytes(vm, input).unwrap();
    vm.transient_roots.push(array.clone());
    let constructor = ExternalMethod {
        owner: ty,
        name: ".ctor".into(),
        assembly: usize::MAX,
        method_args: vec![],
        method_token: None,
        signature: MethodSig {
            has_this: true,
            explicit_this: false,
            generic_arity: 0,
            calling_convention: 0,
            sentinel: None,
            params: vec![TypeSig::SzArray(Box::new(TypeSig::U1))],
            return_type: TypeSig::Void,
        },
    };
    vm.call_external(&constructor, &[value.clone(), array])
        .unwrap();
    value
}

#[test]
fn dev30_compression_zip_strict_end_and_forged_signature_do_not_publish() {
    let mut vm = Runtime::new();
    let endpoint = memory(&mut vm, b"\x01\x03\x00\xfc\xffab");
    let decoder = zip_deflate_stream(&mut vm, endpoint, false, 0, true).unwrap();
    vm.transient_roots.push(decoder.clone());
    // A partial read can produce bytes; reaching the missing terminator fails.
    assert_eq!(read(&mut vm, &decoder, 7).unwrap(), b"ab");
    let error = read(&mut vm, &decoder, 7).unwrap_err();
    assert!(
        matches!(error, Trap::Error(Error::Managed { ref type_name, .. }) if type_name == "System.IO.InvalidDataException"),
        "{error:?}"
    );

    let endpoint = memory(&mut vm, b"\x01\x03\x00\xfc\xffabc");
    let decoder = zip_deflate_stream(&mut vm, endpoint, false, 0, true).unwrap();
    vm.transient_roots.push(decoder.clone());
    let output = bytes(&mut vm, &[91, 92, 93, 94]).unwrap();
    vm.transient_roots.push(output.clone());
    let owner = vm.builtin_type(DEFLATE);
    let mut method = ExternalMethod {
        owner,
        name: "Read".into(),
        assembly: usize::MAX,
        method_args: vec![],
        method_token: None,
        signature: MethodSig {
            has_this: true,
            explicit_this: false,
            generic_arity: 0,
            calling_convention: 0,
            sentinel: None,
            params: vec![
                TypeSig::SzArray(Box::new(TypeSig::U1)),
                TypeSig::I4,
                TypeSig::I4,
            ],
            return_type: TypeSig::I8,
        },
    };
    let args = [
        decoder.clone(),
        output.clone(),
        Value::I32(0),
        Value::I32(4),
    ];
    let before = get(&vm, &decoder, STATE).unwrap();
    let roots = vm.transient_roots.len();
    for variant in 0..4 {
        match variant {
            1 => {
                method.signature.return_type = TypeSig::I4;
                method.signature.explicit_this = true;
            }
            2 => {
                method.signature.explicit_this = false;
                method.signature.calling_convention = 5;
            }
            3 => {
                method.signature.calling_convention = 0;
                method.signature.params[0] = TypeSig::SzArray(Box::new(TypeSig::I4));
            }
            _ => {}
        }
        assert!(vm.compression_call(&method, &args).unwrap().is_err());
        assert_eq!(vm.io_bytes(&output).unwrap(), [91, 92, 93, 94]);
        assert_eq!(get(&vm, &decoder, STATE).unwrap(), before);
        assert_eq!(vm.transient_roots.len(), roots);
    }
    assert_eq!(read(&mut vm, &decoder, 7).unwrap(), b"abc");
    assert_eq!(zip_decode_status(&vm, &decoder).unwrap(), (true, 8, 3));
}
