// SPDX-License-Identifier: MPL-2.0
//! FormatMessage: insert sequences, printf-style argument formats, line
//! width control and the system message table (US English text; the guest
//! has no Japanese message resources).
pub const ALLOCATE_BUFFER: u32 = 0x100;
pub const IGNORE_INSERTS: u32 = 0x200;
pub const FROM_STRING: u32 = 0x400;
pub const FROM_HMODULE: u32 = 0x800;
pub const FROM_SYSTEM: u32 = 0x1000;
pub const ARGUMENT_ARRAY: u32 = 0x2000;
pub const MAX_WIDTH_MASK: u32 = 0xff;
pub const ERROR_MR_MID_NOT_FOUND: u32 = 317;
pub const ERROR_RESOURCE_LANG_NOT_FOUND: u32 = 1815;
type Result<T> = std::result::Result<T, u32>;

const SYSTEM: &[(u32, &str)] = &[
    (0, "The operation completed successfully."),
    (1, "Incorrect function."),
    (2, "The system cannot find the file specified."),
    (3, "The system cannot find the path specified."),
    (4, "The system cannot open the file."),
    (5, "Access is denied."),
    (6, "The handle is invalid."),
    (8, "Not enough memory resources are available to process this command."),
    (13, "The data is invalid."),
    (14, "Not enough memory resources are available to complete this operation."),
    (15, "The system cannot find the drive specified."),
    (18, "There are no more files."),
    (19, "The media is write protected."),
    (21, "The device is not ready."),
    (29, "The system cannot write to the specified device."),
    (30, "The system cannot read from the specified device."),
    (31, "A device attached to the system is not functioning."),
    (32, "The process cannot access the file because it is being used by another process."),
    (33, "The process cannot access the file because another process has locked a portion of the file."),
    (38, "Reached the end of the file."),
    (39, "The disk is full."),
    (50, "The request is not supported."),
    (53, "The network path was not found."),
    (80, "The file exists."),
    (87, "The parameter is incorrect."),
    (109, "The pipe has been ended."),
    (111, "The file name is too long."),
    (112, "There is not enough space on the disk."),
    (120, "This function is not supported on this system."),
    (122, "The data area passed to a system call is too small."),
    (123, "The filename, directory name, or volume label syntax is incorrect."),
    (126, "The specified module could not be found."),
    (127, "The specified procedure could not be found."),
    (145, "The directory is not empty."),
    (158, "The segment is already unlocked."),
    (183, "Cannot create a file when that file already exists."),
    (203, "The system could not find the environment option that was entered."),
    (206, "The filename or extension is too long."),
    (230, "The pipe state is invalid."),
    (232, "The pipe is being closed."),
    (234, "More data is available."),
    (258, "The wait operation timed out."),
    (259, "No more data is available."),
    (267, "The directory name is invalid."),
    (288, "Attempt to release mutex not owned by caller."),
    (298, "Too many posts were made to a semaphore."),
    (317, "The system cannot find message text for message number 0x%1 in the message file for %2."),
    (487, "Attempt to access invalid address."),
    (998, "Invalid access to memory location."),
    (1004, "Invalid flags."),
    (1113, "No mapping for the Unicode character exists in the target multi-byte code page."),
    (1314, "A required privilege is not held by the client."),
    (1400, "Invalid window handle."),
    (1401, "Invalid menu handle."),
    (1402, "Invalid cursor handle."),
    (1407, "Cannot find window class."),
    (1410, "Class already exists."),
    (1411, "Class does not exist."),
    (1413, "Invalid index."),
    (1812, "The specified image file did not contain a resource section."),
    (1813, "The specified resource type cannot be found in the image file."),
    (1814, "The specified resource name cannot be found in the image file."),
    (1815, "The specified resource language ID cannot be found in the image file."),
];

/// System message text for an error code and language (0 = default).
pub fn system_message(id: u32, language: u32) -> Result<String> {
    // US English and the neutral/default selections are installed.
    if !matches!(language, 0 | 0x400 | 0x409 | 0x800 | 0x009) {
        return Err(ERROR_RESOURCE_LANG_NOT_FOUND);
    }
    SYSTEM
        .iter()
        .find(|(n, _)| *n == id)
        .map(|(_, s)| format!("{s}\r\n"))
        .ok_or(ERROR_MR_MID_NOT_FOUND)
}

/// Supplies insert arguments: the 32-bit value at an index, and the text a
/// pointer argument refers to (`wide` selects the string width).
pub trait Arguments {
    fn value(&mut self, index: usize) -> Result<u32>;
    fn text(&mut self, pointer: u32, wide: bool) -> Result<String>;
}

fn printf(spec: &str, args: &mut dyn Arguments, next: &mut usize, wide: bool) -> Result<String> {
    let bytes = spec.as_bytes();
    let mut i = 0;
    let mut flags = String::new();
    while i < bytes.len() && b"-+ #0".contains(&bytes[i]) {
        flags.push(bytes[i] as char);
        i += 1;
    }
    let mut number = |i: &mut usize| -> Result<Option<usize>> {
        if bytes.get(*i) == Some(&b'*') {
            *i += 1;
            let v = args.value(*next)?;
            *next += 1;
            return Ok(Some(v as usize));
        }
        let start = *i;
        while *i < bytes.len() && bytes[*i].is_ascii_digit() {
            *i += 1;
        }
        Ok((start != *i).then(|| spec[start..*i].parse().unwrap_or(0)))
    };
    let width = number(&mut i)?;
    let precision = if bytes.get(i) == Some(&b'.') {
        i += 1;
        Some(number(&mut i)?.unwrap_or(0))
    } else {
        None
    };
    let mut size = None;
    while let Some(&c) = bytes.get(i) {
        match c {
            b'h' | b'l' | b'w' | b'L' => size = Some(c),
            b'I' => {
                size = Some(b'I');
                if spec[i + 1..].starts_with("64") || spec[i + 1..].starts_with("32") {
                    i += 2;
                }
            }
            _ => break,
        }
        i += 1;
    }
    let conv = *bytes.get(i).ok_or(87u32)?;
    let value = args.value(*next)?;
    *next += 1;
    let left = flags.contains('-');
    let zero = flags.contains('0') && !left;
    let body = match conv {
        b's' | b'S' => {
            let w = match (conv, size) {
                (_, Some(b'h')) => false,
                (_, Some(b'l' | b'w')) => true,
                (b'S', _) => !wide,
                _ => wide,
            };
            let mut t = if value == 0 { "(null)".to_owned() } else { args.text(value, w)? };
            if let Some(p) = precision {
                t = t.chars().take(p).collect();
            }
            t
        }
        b'c' | b'C' => char::from_u32(value & 0xffff).unwrap_or('?').to_string(),
        b'd' | b'i' => {
            let v = value as i32;
            let mut t = v.unsigned_abs().to_string();
            if let Some(p) = precision {
                while t.len() < p {
                    t.insert(0, '0');
                }
            }
            let sign = if v < 0 { "-" } else if flags.contains('+') { "+" } else if flags.contains(' ') { " " } else { "" };
            format!("{sign}{t}")
        }
        b'u' => value.to_string(),
        b'x' => format!("{}{value:x}", if flags.contains('#') && value != 0 { "0x" } else { "" }),
        b'X' => format!("{}{value:X}", if flags.contains('#') && value != 0 { "0X" } else { "" }),
        b'o' => format!("{}{value:o}", if flags.contains('#') && value != 0 { "0" } else { "" }),
        b'p' => format!("{value:08X}"),
        _ => return Err(87),
    };
    let pad = width.unwrap_or(0).saturating_sub(body.chars().count());
    Ok(if left {
        format!("{body}{}", " ".repeat(pad))
    } else if zero && matches!(conv, b'd' | b'i' | b'u' | b'x' | b'X' | b'o') {
        let (sign, digits) = body.split_at(usize::from(body.starts_with(['-', '+', ' '])));
        format!("{sign}{}{digits}", "0".repeat(pad))
    } else {
        format!("{}{body}", " ".repeat(pad))
    })
}

/// Expand a message template. `wide` is the W/A form used for the default
/// `!s!` insert width.
pub fn format(template: &str, flags: u32, args: &mut dyn Arguments, wide: bool) -> Result<String> {
    let width = flags & MAX_WIDTH_MASK;
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    // %n is a hard break; source CR/LF pairs are soft when a width is set.
    while let Some(c) = chars.next() {
        if c == '%' && flags & IGNORE_INSERTS == 0 {
            match chars.next() {
                None => break,
                Some('0') => return Ok(out),
                Some('n') => out.push_str("\r\n"),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(d @ '1'..='9') => {
                    let mut n = d.to_digit(10).unwrap() as usize;
                    if let Some(&e) = chars.peek()
                        && let Some(v) = e.to_digit(10)
                    {
                        n = n * 10 + v as usize;
                        chars.next();
                    }
                    let mut spec = String::from("s");
                    if chars.peek() == Some(&'!') {
                        chars.next();
                        spec.clear();
                        for f in chars.by_ref() {
                            if f == '!' {
                                break;
                            }
                            spec.push(f);
                        }
                    }
                    let mut next = n - 1;
                    out.push_str(&printf(&spec, args, &mut next, wide)?);
                }
                Some(other) => out.push(other),
            }
        } else if c == '%' {
            // IGNORE_INSERTS copies inserts verbatim but still ends at %0.
            if chars.peek() == Some(&'0') {
                return Ok(out);
            }
            out.push('%');
        } else if width != 0 && (c == '\r' || c == '\n') {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    if width != 0 && width != MAX_WIDTH_MASK {
        out = wrap(&out, width as usize);
    }
    Ok(out)
}

fn wrap(text: &str, width: usize) -> String {
    let mut out = String::new();
    for (i, line) in text.split("\r\n").enumerate() {
        if i > 0 {
            out.push_str("\r\n");
        }
        let mut column = 0;
        for word in line.split(' ') {
            let n = word.chars().count();
            if column > 0 && column + 1 + n > width {
                out.push_str("\r\n");
                column = 0;
            } else if column > 0 {
                out.push(' ');
                column += 1;
            }
            out.push_str(word);
            column += n;
        }
    }
    out
}
