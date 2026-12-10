// SPDX-License-Identifier: MPL-2.0
use super::*;

const BYTE_INPUT: &str = "System.ReadOnlySpan`1[System.Byte]";
const CHAR_INPUT: &str = "System.ReadOnlySpan`1[System.Char]";
const BYTE_OUTPUT: &str = "System.Span`1[System.Byte]";
const CHAR_OUTPUT: &str = "System.Span`1[System.Char]";

impl Runtime {
    fn decode_span_scalar(
        &self,
        input: &Value,
        offset: usize,
        left: usize,
        utf16: bool,
    ) -> Result<(i32, u32, usize)> {
        let read = |i| {
            self.read_byref(&self.span_element_address(input, (offset + i) as i32)?)?
                .as_i32()
        };
        let first = read(0usize)? as u32;
        if first <= 0x7f {
            return Ok((0, first, 1));
        }
        if utf16 {
            let mut units = [first as u16, 0];
            let count = if high(units[0]) && left > 1 {
                units[1] = read(1)? as u16;
                2
            } else {
                1
            };
            return Ok(encoding::decode_utf16(&units[..count], false));
        }
        let mut bytes = [first as u8, 0, 0, 0];
        let width = match bytes[0] {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => 1,
        };
        let count = left.min(width);
        for (i, b) in bytes.iter_mut().take(count).enumerate().skip(1) {
            *b = read(i)? as u8;
        }
        Ok(encoding::decode_utf8(&bytes[..count]))
    }

    pub(super) fn transcode_utf8(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        params: &[&str],
        ret: &str,
    ) -> VmResult<Option<Value>> {
        if e.signature.has_this || !e.method_args.is_empty() {
            return Err(unsupported(e));
        }
        if e.name == "IsValid" && params == [BYTE_INPUT] && ret == "System.Boolean" {
            let len = self.text_span(&args[0], 5, false)?;
            self.charge_bulk_steps(len as u64)?;
            let mut i = 0;
            while i < len {
                let (status, _, n) = self.decode_span_scalar(&args[0], i, len - i, false)?;
                if status != 0 {
                    return Ok(Some(Value::I32(0)));
                }
                i += n;
            }
            return Ok(Some(Value::I32(1)));
        }
        let wide = match (e.name.as_str(), params) {
            (
                "ToUtf16",
                [
                    BYTE_INPUT,
                    CHAR_OUTPUT,
                    "System.Int32&",
                    "System.Int32&",
                    "System.Boolean",
                    "System.Boolean",
                ],
            ) => false,
            (
                "FromUtf16",
                [
                    CHAR_INPUT,
                    BYTE_OUTPUT,
                    "System.Int32&",
                    "System.Int32&",
                    "System.Boolean",
                    "System.Boolean",
                ],
            ) => true,
            _ => return Err(unsupported(e)),
        };
        if ret != STATUS {
            return Err(unsupported(e));
        }
        let n = self.text_span(&args[0], if wide { 3 } else { 5 }, false)?;
        let cap = self.text_span(&args[1], if wide { 5 } else { 3 }, true)?;
        self.text_span_output(&args[2], &TypeHandle::builtin(8))?;
        self.text_span_output(&args[3], &TypeHandle::builtin(8))?;
        let replace = args[4].as_i32()? != 0;
        let final_block = args[5].as_i32()? != 0;
        let (mut src, mut dst) = (0, 0);
        let status = loop {
            if src == n {
                break 0;
            }
            let (status, point, used) = self.decode_span_scalar(&args[0], src, n - src, wide)?;
            self.charge_bulk_steps(used as u64)?;
            if status == 2 && !final_block {
                break 2;
            }
            if status != 0 && !replace {
                break 3;
            }
            let c = char::from_u32(point).ok_or_else(|| invalid("invalid decoded scalar"))?;
            let count = if wide { c.len_utf8() } else { c.len_utf16() };
            if cap - dst < count {
                break 1;
            }
            let mut write = |value| -> Result<()> {
                let address = self.span_element_address(&args[1], dst as i32)?;
                self.write_byref(&address, Value::I32(value))?;
                dst += 1;
                Ok(())
            };
            if wide {
                for b in c.encode_utf8(&mut [0; 4]).bytes() {
                    write(i32::from(b))?;
                }
            } else {
                for &v in c.encode_utf16(&mut [0; 2]).iter() {
                    write(i32::from(v))?;
                }
            }
            src += used;
        };
        self.text_out(&args[2], Value::I32(src as i32))?;
        self.text_out(&args[3], Value::I32(dst as i32))?;
        Ok(Some(Value::I32(status)))
    }
}
