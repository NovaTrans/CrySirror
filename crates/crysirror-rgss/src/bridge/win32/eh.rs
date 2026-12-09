// SPDX-License-Identifier: MPL-2.0
//! Native MSVC exception frame handlers: `_except_handler3` scope tables
//! (__try/__except/__finally) and the C++ `__CxxFrameHandler` (FuncInfo
//! magic 0x19930520..22): try-block matching by type name, catch-object
//! copies, unwind-map destructors and catch funclets.
use super::guest::{self, Return, Verdict};
use anyhow::Result;
use crysirror_ruby::Vm;

const CXX_EXCEPTION: u32 = 0xe06d_7363;

fn r(vm: &mut Vm, a: u32) -> Result<u32> {
    guest::read(vm, a)
}

/// Run funclet code with EBP set; Err(Verdict) when control left the level.
fn funclet(vm: &mut Vm, address: u32, ebp: u32) -> Result<std::result::Result<u32, Verdict>> {
    Ok(match guest::call_with_ebp(vm, address, ebp)? {
        Return::Value(v) => Ok(v),
        unwound => Err(Verdict::Left(unwound)),
    })
}

/// Run __finally blocks of an EH3 frame down to `stop`.
fn local_unwind3(vm: &mut Vm, frame: u32, stop: u32) -> Result<Option<Verdict>> {
    let table = r(vm, frame + 8)?;
    for _ in 0..1024 {
        let level = r(vm, frame + 12)?;
        if level == u32::MAX || level == stop {
            break;
        }
        let entry = table + level * 12;
        let enclosing = r(vm, entry)?;
        guest::write(vm, frame + 12, enclosing)?;
        if r(vm, entry + 4)? == 0 {
            let handler = r(vm, entry + 8)?;
            if let Err(v) = funclet(vm, handler, frame + 16)? {
                return Ok(Some(v));
            }
        }
    }
    Ok(None)
}

pub(super) fn except_handler3(vm: &mut Vm, rec: u32, frame: u32, ctx: u32, unwinding: bool) -> Result<Verdict> {
    if unwinding {
        return Ok(local_unwind3(vm, frame, u32::MAX)?.unwrap_or(Verdict::Search));
    }
    // EXCEPTION_POINTERS for GetExceptionInformation at [ebp-0x14].
    let pointers = frame.wrapping_sub(0x20);
    guest::write(vm, pointers, rec)?;
    guest::write(vm, pointers + 4, ctx)?;
    guest::write(vm, frame.wrapping_sub(4), pointers)?;
    let table = r(vm, frame + 8)?;
    let mut level = r(vm, frame + 12)?;
    for _ in 0..1024 {
        if level == u32::MAX {
            break;
        }
        let entry = table + level * 12;
        let (enclosing, filter, handler) = (r(vm, entry)?, r(vm, entry + 4)?, r(vm, entry + 8)?);
        if filter != 0 {
            let verdict = match funclet(vm, filter, frame + 16)? {
                Ok(v) => v as i32,
                Err(v) => return Ok(v),
            };
            if verdict < 0 {
                return Ok(Verdict::Continue);
            }
            if verdict > 0 {
                if let Some(left) = guest::rtl_unwind(vm, frame, rec)? {
                    return Ok(Verdict::Left(left));
                }
                if let Some(v) = local_unwind3(vm, frame, level)? {
                    return Ok(v);
                }
                guest::write(vm, frame + 12, enclosing)?;
                let esp = r(vm, frame.wrapping_sub(8))?;
                guest::resume_at(vm, handler, esp, frame + 16)?;
                return Ok(Verdict::Resumed);
            }
        }
        level = enclosing;
    }
    Ok(Verdict::Search)
}

fn c_string(vm: &mut Vm, mut a: u32) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for _ in 0..4096 {
        let mut b = [0u8; 1];
        crate::bridge::win32::state(vm)?.win32_memory.read(a, &mut b).map_err(|e| anyhow::anyhow!("type name ({e})"))?;
        if b[0] == 0 {
            break;
        }
        out.push(b[0]);
        a += 1;
    }
    Ok(out)
}

/// Unwind-map destructors from the current state down to `to`.
fn local_unwind_cxx(vm: &mut Vm, frame: u32, func_info: u32, to: u32) -> Result<Option<Verdict>> {
    let map = r(vm, func_info + 8)?;
    let max = r(vm, func_info + 4)?;
    for _ in 0..4096 {
        let state = r(vm, frame + 8)?;
        if state == to || state == u32::MAX || state >= max {
            break;
        }
        let entry = map + state * 8;
        let (next, action) = (r(vm, entry)?, r(vm, entry + 4)?);
        guest::write(vm, frame + 8, next)?;
        if action != 0 {
            if let Err(v) = funclet(vm, action, frame + 12)? {
                return Ok(Some(v));
            }
        }
    }
    Ok(None)
}

pub(super) fn cxx_frame_handler(vm: &mut Vm, rec: u32, frame: u32, _ctx: u32, unwinding: bool) -> Result<Verdict> {
    let func_info = guest::eax(vm)?;
    if !(0x1993_0520..=0x1993_0522).contains(&r(vm, func_info)?) {
        return Ok(Verdict::Search);
    }
    if unwinding {
        return Ok(local_unwind_cxx(vm, frame, func_info, u32::MAX)?.unwrap_or(Verdict::Search));
    }
    if r(vm, rec)? != CXX_EXCEPTION || r(vm, rec + 16)? < 3 {
        return Ok(Verdict::Search);
    }
    let (object, throw_info) = (r(vm, rec + 24)?, r(vm, rec + 28)?);
    let catchables = r(vm, throw_info + 12)?;
    let count = r(vm, catchables)?.min(64);
    let mut types = Vec::new();
    for k in 0..count {
        let ct = r(vm, catchables + 4 + k * 4)?;
        let descriptor = r(vm, ct + 4)?;
        let name = c_string(vm, descriptor + 8)?;
        types.push((ct, name));
    }
    let state = r(vm, frame + 8)?;
    let (tries, map) = (r(vm, func_info + 12)?, r(vm, func_info + 16)?);
    for t in 0..tries.min(1024) {
        let block = map + t * 20;
        let (low, high, catch_high, catches, handlers) =
            (r(vm, block)?, r(vm, block + 4)?, r(vm, block + 8)?, r(vm, block + 12)?, r(vm, block + 16)?);
        if (state as i32) < low as i32 || state as i32 > high as i32 {
            continue;
        }
        for h in 0..catches.min(256) {
            let ht = handlers + h * 16;
            let (adjectives, ty, disp, address) = (r(vm, ht)?, r(vm, ht + 4)?, r(vm, ht + 8)?, r(vm, ht + 12)?);
            let matched = if ty == 0 {
                Some(None)
            } else {
                let want = c_string(vm, ty + 8)?;
                types.iter().find(|(_, n)| *n == want).map(|(ct, _)| Some(*ct))
            };
            let Some(catchable) = matched else { continue };
            // Global then local unwind to the try block.
            if let Some(left) = guest::rtl_unwind(vm, frame, rec)? {
                return Ok(Verdict::Left(left));
            }
            if let Some(v) = local_unwind_cxx(vm, frame, func_info, low)? {
                return Ok(v);
            }
            let ebp = frame + 12;
            if let (Some(ct), true) = (catchable, ty != 0 && disp != 0) {
                let dest = ebp.wrapping_add(disp);
                let adjusted = object.wrapping_add(r(vm, ct + 8)?);
                if adjectives & 8 != 0 {
                    guest::write(vm, dest, adjusted)?;
                } else {
                    let (properties, size, copy) = (r(vm, ct)?, r(vm, ct + 20)?, r(vm, ct + 24)?);
                    if properties & 1 == 0 && copy != 0 {
                        // Copy constructor: thiscall(dest, source).
                        crate::bridge::win32::state(vm)?;
                        match guest::call_regs(vm, copy, &[adjusted], &[(crysirror_x86::ECX, dest)])? {
                            Return::Value(_) => {}
                            unwound => return Ok(Verdict::Left(unwound)),
                        }
                    } else {
                        let mut bytes = vec![0u8; size.min(0x10000) as usize];
                        let mem = &mut crate::bridge::win32::state(vm)?.win32_memory;
                        let _ = mem.read(adjusted, &mut bytes);
                        let _ = mem.write(dest, &bytes);
                    }
                }
            }
            guest::write(vm, frame + 8, high.wrapping_add(1))?;
            // CallCatchBlock keeps the frame's saved ESP across the catch
            // block, which may store its own ESP there for nested throws.
            let esp = r(vm, frame.wrapping_sub(4))?;
            let continuation = match funclet(vm, address, ebp)? {
                Ok(v) => v,
                Err(v) => return Ok(v),
            };
            // Destroy the thrown object after the catch completes.
            let destructor = r(vm, throw_info + 4)?;
            if destructor != 0 && object != 0 {
                if let Return::Unwound(u) = guest::call_regs(vm, destructor, &[], &[(crysirror_x86::ECX, object)])? {
                    return Ok(Verdict::Left(Return::Unwound(u)));
                }
            }
            let _ = catch_high;
            guest::write(vm, frame.wrapping_sub(4), esp)?;
            guest::resume_at(vm, continuation, esp, ebp)?;
            return Ok(Verdict::Resumed);
        }
    }
    Ok(Verdict::Search)
}
