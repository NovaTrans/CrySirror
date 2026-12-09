//! Pre-decoded execution of the scalar CIL subset.
//!
//! Each validated body is decoded once into a table indexed by IL offset.
//! Locals, arguments, constants, stack shuffles, integer/floating arithmetic,
//! comparisons and branches run here against the top frame with the same
//! numeric helpers and bookkeeping as `step`. Every other instruction, and
//! any instruction after a prefix, is `Slow` and runs through `step`.
use super::*;

#[derive(Clone, Copy, Debug)]
pub(crate) enum FastOp {
    Slow,
    Nop { next: u32 },
    LdArg { index: u16, next: u32 },
    StArg { index: u16, next: u32 },
    LdLoc { index: u16, next: u32 },
    StLoc { index: u16, next: u32 },
    LdNull { next: u32 },
    LdI4 { value: i32, next: u32 },
    LdI8 { value: i64, next: u32 },
    LdR4 { value: f32, next: u32 },
    LdR8 { value: f64, next: u32 },
    Dup { next: u32 },
    Pop { next: u32 },
    Br { to: u32 },
    BrTrue { to: u32, next: u32 },
    BrFalse { to: u32, next: u32 },
    /// `kind` uses the same numbering as `step` (3 = beq .. 12 = blt.un).
    BrCmp { kind: u8, to: u32, next: u32 },
    Binary { op: u16, next: u32 },
    Unary { op: u16, next: u32 },
    Conv { op: u16, next: u32 },
    Cmp { op: u16, next: u32 },
    /// `ldfld`/`stfld` through a field the slow path already resolved for
    /// this site; unresolved sites and unusual receivers run in `step`.
    LdFld { token: u32, next: u32 },
    StFld { token: u32, next: u32 },
}

fn read<const N: usize>(code: &[u8], at: usize) -> Option<[u8; N]> {
    code.get(at..at + N)?.try_into().ok()
}

/// Decode `code`; an instruction whose operands or branch targets cannot be
/// confirmed against the validated boundaries stays `Slow`.
pub(crate) fn decode(code: &[u8], boundaries: &HashSet<usize>) -> Arc<[FastOp]> {
    let mut out = vec![FastOp::Slow; code.len()];
    let fits = |v: usize| u32::try_from(v).ok();
    let mut pc = 0usize;
    while pc < code.len() {
        let start = pc;
        let first = code[pc];
        let (op, mut at) = if first == 0xfe {
            match code.get(pc + 1) {
                Some(&b) => (0xfe00 | u16::from(b), pc + 2),
                None => break,
            }
        } else {
            (u16::from(first), pc + 1)
        };
        let mut length = None::<usize>;
        let decoded = (|| -> Option<FastOp> {
            let at0 = at;
            let next = |len: usize| fits(at0 + len);
            let target = |base: usize, rel: i64| -> Option<u32> {
                let t = usize::try_from(base as i64 + rel).ok()?;
                boundaries.contains(&t).then_some(t as u32)
            };
            Some(match op {
                0x00 => FastOp::Nop { next: next(0)? },
                0x02..=0x05 => FastOp::LdArg { index: op - 0x02, next: next(0)? },
                0x06..=0x09 => FastOp::LdLoc { index: op - 0x06, next: next(0)? },
                0x0a..=0x0d => FastOp::StLoc { index: op - 0x0a, next: next(0)? },
                0x0e => FastOp::LdArg { index: u16::from(*code.get(at0)?), next: next(1)? },
                0x10 => FastOp::StArg { index: u16::from(*code.get(at0)?), next: next(1)? },
                0x11 => FastOp::LdLoc { index: u16::from(*code.get(at0)?), next: next(1)? },
                0x13 => FastOp::StLoc { index: u16::from(*code.get(at0)?), next: next(1)? },
                0xfe09 => FastOp::LdArg { index: u16::from_le_bytes(read(code, at0)?), next: next(2)? },
                0xfe0b => FastOp::StArg { index: u16::from_le_bytes(read(code, at0)?), next: next(2)? },
                0xfe0c => FastOp::LdLoc { index: u16::from_le_bytes(read(code, at0)?), next: next(2)? },
                0xfe0e => FastOp::StLoc { index: u16::from_le_bytes(read(code, at0)?), next: next(2)? },
                0x14 => FastOp::LdNull { next: next(0)? },
                0x15..=0x1e => FastOp::LdI4 { value: op as i32 - 0x16, next: next(0)? },
                0x1f => FastOp::LdI4 { value: i32::from(*code.get(at0)? as i8), next: next(1)? },
                0x20 => FastOp::LdI4 { value: i32::from_le_bytes(read(code, at0)?), next: next(4)? },
                0x21 => FastOp::LdI8 { value: i64::from_le_bytes(read(code, at0)?), next: next(8)? },
                0x22 => FastOp::LdR4 { value: f32::from_le_bytes(read(code, at0)?), next: next(4)? },
                0x23 => FastOp::LdR8 { value: f64::from_le_bytes(read(code, at0)?), next: next(8)? },
                0x25 => FastOp::Dup { next: next(0)? },
                0x26 => FastOp::Pop { next: next(0)? },
                0x2b..=0x44 => {
                    let short = op <= 0x37;
                    let (rel, len) = if short {
                        (i64::from(*code.get(at0)? as i8), 1)
                    } else {
                        (i64::from(i32::from_le_bytes(read(code, at0)?)), 4)
                    };
                    let after = at0 + len;
                    let to = target(after, rel)?;
                    let next = fits(after)?;
                    match if short { op - 0x2b } else { op - 0x38 } {
                        0 => FastOp::Br { to },
                        1 => FastOp::BrFalse { to, next },
                        2 => FastOp::BrTrue { to, next },
                        kind => FastOp::BrCmp { kind: kind as u8, to, next },
                    }
                }
                0x58..=0x64 | 0xd6..=0xdb => FastOp::Binary { op, next: next(0)? },
                0x65 | 0x66 => FastOp::Unary { op, next: next(0)? },
                0x67..=0x6e | 0x76 | 0x82..=0x8b | 0xb3..=0xba | 0xd1..=0xd5 | 0xe0 => {
                    FastOp::Conv { op, next: next(0)? }
                }
                0xfe01..=0xfe05 => FastOp::Cmp { op, next: next(0)? },
                0x7b => FastOp::LdFld { token: u32::from_le_bytes(read(code, at0)?), next: next(4)? },
                0x7d => FastOp::StFld { token: u32::from_le_bytes(read(code, at0)?), next: next(4)? },
                _ => return None,
            })
        })();
        if let Some(op) = decoded {
            let next = match op {
                FastOp::Br { .. } => None,
                FastOp::Nop { next }
                | FastOp::LdArg { next, .. }
                | FastOp::StArg { next, .. }
                | FastOp::LdLoc { next, .. }
                | FastOp::StLoc { next, .. }
                | FastOp::LdNull { next }
                | FastOp::LdI4 { next, .. }
                | FastOp::LdI8 { next, .. }
                | FastOp::LdR4 { next, .. }
                | FastOp::LdR8 { next, .. }
                | FastOp::Dup { next }
                | FastOp::Pop { next }
                | FastOp::BrTrue { next, .. }
                | FastOp::BrFalse { next, .. }
                | FastOp::BrCmp { next, .. }
                | FastOp::Binary { next, .. }
                | FastOp::Unary { next, .. }
                | FastOp::Conv { next, .. }
                | FastOp::Cmp { next, .. }
                | FastOp::LdFld { next, .. }
                | FastOp::StFld { next, .. } => Some(next as usize),
                FastOp::Slow => None,
            };
            // The fall-through offset must itself be an instruction (or the
            // end of the body, which `step` reports when reached).
            if next.is_none_or(|n| n == code.len() || boundaries.contains(&n)) {
                out[start] = op;
            }
            if let Some(n) = next {
                length = Some(n - start);
            }
        }
        // Advance to the following validated boundary.
        at = start + length.unwrap_or(1);
        while at < code.len() && !boundaries.contains(&at) {
            at += 1;
        }
        pc = at;
    }
    out.into()
}

/// Scalars copy without the out-of-line derived `Clone`.
#[inline(always)]
fn copy(v: &Value) -> Value {
    match v {
        Value::I32(x) => Value::I32(*x),
        Value::I64(x) => Value::I64(*x),
        Value::F32(x) => Value::F32(*x),
        Value::F64(x) => Value::F64(*x),
        Value::NativeInt(x) => Value::NativeInt(*x),
        Value::Null => Value::Null,
        Value::Object(o) => Value::Object(*o),
        other => other.clone(),
    }
}

fn compare_kind(kind: u8, x: &Value, b: &Value) -> Result<bool> {
    Ok(match kind {
        3 => numeric::compare(0xfe01, x, b)?,
        4 => numeric::compare(0xfe01, x, b)? || numeric::compare(0xfe02, x, b)?,
        5 => numeric::compare(0xfe02, x, b)?,
        6 => numeric::compare(0xfe01, x, b)? || numeric::compare(0xfe04, x, b)?,
        7 => numeric::compare(0xfe04, x, b)?,
        8 => !numeric::compare(0xfe01, x, b)?,
        9 => numeric::compare(0xfe01, x, b)? || numeric::compare(0xfe03, x, b)?,
        10 => numeric::compare(0xfe03, x, b)?,
        11 => numeric::compare(0xfe01, x, b)? || numeric::compare(0xfe05, x, b)?,
        12 => numeric::compare(0xfe05, x, b)?,
        _ => return Err(invalid("invalid fast branch kind")),
    })
}

#[inline]
fn has_byref_operand(stack: &[Value]) -> bool {
    matches!(stack, [.., Value::ByRef(_), _] | [.., _, Value::ByRef(_)])
}

impl Runtime {
    /// Execute consecutive fast instructions of the top frame `id`. Returns
    /// when the next instruction needs `step` (including after any prefix).
    pub(super) fn run_fast(&mut self, id: u64) -> VmResult<()> {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        if self.frames.last().is_some_and(|f| f.id == id && f.pc == 0 && f.leaf.is_some()) {
            self.try_leaf_jit(id)?;
        }
        loop {
            {
                let Some(f) = self.frames.last() else { return Ok(()) };
                if f.id != id {
                    return Ok(());
                }
                let p = &f.prefixes;
                if p.constrained.is_some() || p.volatile || p.readonly || p.tail {
                    return Ok(());
                }
                if matches!(f.fast.get(f.pc), None | Some(FastOp::Slow)) {
                    return Ok(());
                }
            }
            // Run a batch of scalar instructions with the bookkeeping of
            // `step` applied once: the batch ends before the instruction
            // whose thread safepoint would hand off, and within the step
            // budget, so both trigger on the same instruction as singly.
            let mut batch = 64u64.min(127u64.saturating_sub(u64::from(self.thread_quantum)));
            if let Some(limit) = self.config.max_steps {
                batch = batch.min(limit.saturating_sub(self.steps));
            }
            if batch > 0 {
                self.gc_safepoint()?;
                let (done, result) = self.fast_batch(batch);
                self.steps += done;
                self.thread_quantum += done as u16;
                result?;
                if done > 0 {
                    continue;
                }
            }
            // Same per-instruction bookkeeping as `step`.
            self.thread_safepoint()?;
            self.steps = self
                .steps
                .checked_add(1)
                .ok_or_else(|| Error::ResourceLimit("instruction counter overflow".into()))?;
            if self.config.max_steps.is_some_and(|limit| self.steps > limit) {
                return Err(Error::ResourceLimit("instruction budget exhausted".into()).into());
            }
            self.gc_safepoint()?;
            let f = self
                .frames
                .last_mut()
                .ok_or_else(|| invalid("empty interpreter call stack"))?;
            let pc = f.pc;
            f.last_pc = pc;
            let op = f.fast[pc];
            let max = usize::from(f.body.max_stack);
            macro_rules! pop {
                () => {
                    f.stack.pop().ok_or_else(|| invalid("evaluation stack underflow"))?
                };
            }
            macro_rules! push {
                ($v:expr) => {{
                    let v = $v;
                    if f.stack.len() >= max {
                        return Err(invalid("method exceeds declared maxstack").into());
                    }
                    f.stack.push(v);
                }};
            }
            match op {
                FastOp::Slow => unreachable!(),
                FastOp::Nop { next } => f.pc = next as usize,
                FastOp::LdArg { index, next } => {
                    let v = f
                        .args
                        .get(usize::from(index))
                        .map(copy)
                        .ok_or_else(|| invalid("invalid argument index"))?;
                    push!(v);
                    f.pc = next as usize;
                }
                FastOp::StArg { index, next } => {
                    let v = pop!();
                    *f.args
                        .get_mut(usize::from(index))
                        .ok_or_else(|| invalid("invalid argument store"))? = v;
                    f.pc = next as usize;
                }
                FastOp::LdLoc { index, next } => {
                    let v = f
                        .locals
                        .get(usize::from(index))
                        .map(copy)
                        .ok_or_else(|| invalid("invalid local index"))?;
                    push!(v);
                    f.pc = next as usize;
                }
                FastOp::StLoc { index, next } => {
                    let v = pop!();
                    *f.locals
                        .get_mut(usize::from(index))
                        .ok_or_else(|| invalid("invalid local index"))? = v;
                    f.pc = next as usize;
                }
                FastOp::LdNull { next } => {
                    push!(Value::Null);
                    f.pc = next as usize;
                }
                FastOp::LdI4 { value, next } => {
                    push!(Value::I32(value));
                    f.pc = next as usize;
                }
                FastOp::LdI8 { value, next } => {
                    push!(Value::I64(value));
                    f.pc = next as usize;
                }
                FastOp::LdR4 { value, next } => {
                    push!(Value::F32(value));
                    f.pc = next as usize;
                }
                FastOp::LdR8 { value, next } => {
                    push!(Value::F64(value));
                    f.pc = next as usize;
                }
                FastOp::Dup { next } => {
                    let v = f
                        .stack
                        .last()
                        .map(copy)
                        .ok_or_else(|| invalid("dup on empty stack"))?;
                    push!(v);
                    f.pc = next as usize;
                }
                FastOp::Pop { next } => {
                    pop!();
                    f.pc = next as usize;
                }
                FastOp::Br { to } => f.pc = to as usize,
                FastOp::BrTrue { to, next } => {
                    let v = pop!();
                    f.pc = if truthy(&v)? { to } else { next } as usize;
                }
                FastOp::BrFalse { to, next } => {
                    let v = pop!();
                    f.pc = if truthy(&v)? { next } else { to } as usize;
                }
                FastOp::BrCmp { kind, to, next } => {
                    let b = pop!();
                    let x = pop!();
                    f.pc = if compare_kind(kind, &x, &b)? { to } else { next } as usize;
                }
                FastOp::Binary { op, next } => {
                    if matches!(op, 0x58 | 0x59) && has_byref_operand(&f.stack) {
                        return self.step_counted_slow();
                    }
                    let b = pop!();
                    let x = pop!();
                    push!(numeric::binary(op, x, b)?);
                    f.pc = next as usize;
                }
                FastOp::Unary { op, next } => {
                    let v = pop!();
                    push!(numeric::unary(op, v)?);
                    f.pc = next as usize;
                }
                FastOp::Conv { op, next } => {
                    if matches!(op, 0xd3 | 0xe0)
                        && matches!(f.stack.last(), Some(Value::ByRef(_) | Value::Object(_) | Value::Null))
                    {
                        // Byref-to-native conversion needs the full address model.
                        f.pc = pc;
                        return self.step_counted_slow();
                    }
                    let v = pop!();
                    push!(numeric::convert(op, v)?);
                    f.pc = next as usize;
                }
                FastOp::Cmp { op, next } => {
                    let b = pop!();
                    let x = pop!();
                    push!(Value::I32(i32::from(numeric::compare(op, &x, &b)?)));
                    f.pc = next as usize;
                }
                FastOp::LdFld { token, next } => {
                    let serial = f.serial;
                    let receiver = match f.stack.last() {
                        Some(Value::Object(o)) => Some(*o),
                        _ => None,
                    };
                    let value = receiver.and_then(|o| {
                        let Some(SiteEntry::Field(field)) = self.site_cache.get(&(serial, token)) else { return None };
                        if field.owner.is_builtin() {
                            return None;
                        }
                        match self.heap.get(o).ok()? {
                            ObjectData::Instance { fields, .. } => fields.get(field).map(copy),
                            _ => None,
                        }
                    });
                    let Some(value) = value else {
                        self.steps -= 1;
                        return Ok(());
                    };
                    let f = self.frames.last_mut().expect("top frame");
                    *f.stack.last_mut().expect("receiver") = value;
                    f.pc = next as usize;
                }
                FastOp::StFld { token, next } => {
                    let serial = f.serial;
                    let n = f.stack.len();
                    let object = match n.checked_sub(2).and_then(|i| f.stack.get(i)) {
                        Some(Value::Object(o)) => Some(*o),
                        _ => None,
                    };
                    let field = object.and_then(|o| {
                        let Some(SiteEntry::Field(field)) = self.site_cache.get(&(serial, token)) else { return None };
                        (!field.owner.is_builtin() && matches!(self.heap.get(o).ok()?, ObjectData::Instance { .. })).then(|| field.clone())
                    });
                    let (Some(object), Some(field)) = (object, field) else {
                        self.steps -= 1;
                        return Ok(());
                    };
                    let f = self.frames.last_mut().expect("top frame");
                    let value = f.stack.pop().expect("value");
                    f.stack.pop();
                    f.pc = next as usize;
                    self.write_byref(&ManagedByRef::Field { object, field }, value)?;
                }
            }
        }
    }

    /// Execute up to `limit` consecutive scalar instructions of the top
    /// frame (no field access, prefix or slow instruction), returning how
    /// many ran (an instruction that fails counts, as in `step`).
    fn fast_batch(&mut self, limit: u64) -> (u64, VmResult<()>) {
        let mut done = 0u64;
        let Some(f) = self.frames.last_mut() else { return (0, Ok(())) };
        let max = usize::from(f.body.max_stack);
        let result = (|| -> VmResult<()> {
            while done < limit {
                let pc = f.pc;
                let Some(&op) = f.fast.get(pc) else { return Ok(()) };
                macro_rules! pop {
                    () => {
                        f.stack.pop().ok_or_else(|| invalid("evaluation stack underflow"))?
                    };
                }
                macro_rules! push {
                    ($v:expr) => {{
                        let v = $v;
                        if f.stack.len() >= max {
                            return Err(invalid("method exceeds declared maxstack").into());
                        }
                        f.stack.push(v);
                    }};
                }
                match op {
                    FastOp::Slow | FastOp::LdFld { .. } | FastOp::StFld { .. } => return Ok(()),
                    FastOp::Binary { op: 0x58 | 0x59, .. } if has_byref_operand(&f.stack) => return Ok(()),
                    FastOp::Conv { op: 0xd3 | 0xe0, .. }
                        if matches!(f.stack.last(), Some(Value::ByRef(_) | Value::Object(_) | Value::Null)) =>
                    {
                        return Ok(());
                    }
                    _ => {}
                }
                done += 1;
                f.last_pc = pc;
                match op {
                    FastOp::Nop { next } => f.pc = next as usize,
                    FastOp::LdArg { index, next } => {
                        let v = f.args.get(usize::from(index)).map(copy).ok_or_else(|| invalid("invalid argument index"))?;
                        push!(v);
                        f.pc = next as usize;
                    }
                    FastOp::StArg { index, next } => {
                        let v = pop!();
                        *f.args.get_mut(usize::from(index)).ok_or_else(|| invalid("invalid argument store"))? = v;
                        f.pc = next as usize;
                    }
                    FastOp::LdLoc { index, next } => {
                        let v = f.locals.get(usize::from(index)).map(copy).ok_or_else(|| invalid("invalid local index"))?;
                        push!(v);
                        f.pc = next as usize;
                    }
                    FastOp::StLoc { index, next } => {
                        let v = pop!();
                        *f.locals.get_mut(usize::from(index)).ok_or_else(|| invalid("invalid local index"))? = v;
                        f.pc = next as usize;
                    }
                    FastOp::LdNull { next } => {
                        push!(Value::Null);
                        f.pc = next as usize;
                    }
                    FastOp::LdI4 { value, next } => {
                        push!(Value::I32(value));
                        f.pc = next as usize;
                    }
                    FastOp::LdI8 { value, next } => {
                        push!(Value::I64(value));
                        f.pc = next as usize;
                    }
                    FastOp::LdR4 { value, next } => {
                        push!(Value::F32(value));
                        f.pc = next as usize;
                    }
                    FastOp::LdR8 { value, next } => {
                        push!(Value::F64(value));
                        f.pc = next as usize;
                    }
                    FastOp::Dup { next } => {
                        let v = f.stack.last().map(copy).ok_or_else(|| invalid("dup on empty stack"))?;
                        push!(v);
                        f.pc = next as usize;
                    }
                    FastOp::Pop { next } => {
                        pop!();
                        f.pc = next as usize;
                    }
                    FastOp::Br { to } => f.pc = to as usize,
                    FastOp::BrTrue { to, next } => {
                        let v = pop!();
                        f.pc = if truthy(&v)? { to } else { next } as usize;
                    }
                    FastOp::BrFalse { to, next } => {
                        let v = pop!();
                        f.pc = if truthy(&v)? { next } else { to } as usize;
                    }
                    FastOp::BrCmp { kind, to, next } => {
                        let b = pop!();
                        let x = pop!();
                        f.pc = if compare_kind(kind, &x, &b)? { to } else { next } as usize;
                    }
                    FastOp::Binary { op, next } => {
                        let b = pop!();
                        let x = pop!();
                        push!(numeric::binary(op, x, b)?);
                        f.pc = next as usize;
                    }
                    FastOp::Unary { op, next } => {
                        let v = pop!();
                        push!(numeric::unary(op, v)?);
                        f.pc = next as usize;
                    }
                    FastOp::Conv { op, next } => {
                        let v = pop!();
                        push!(numeric::convert(op, v)?);
                        f.pc = next as usize;
                    }
                    FastOp::Cmp { op, next } => {
                        let b = pop!();
                        let x = pop!();
                        push!(Value::I32(i32::from(numeric::compare(op, &x, &b)?)));
                        f.pc = next as usize;
                    }
                    FastOp::Slow | FastOp::LdFld { .. } | FastOp::StFld { .. } => unreachable!(),
                }
            }
            Ok(())
        })();
        (done, result)
    }

    /// The fast path already counted this instruction; undo that so `step`
    /// counts it once when it executes the address operation.
    fn step_counted_slow(&mut self) -> VmResult<()> {
        self.steps -= 1;
        Ok(())
    }
}
