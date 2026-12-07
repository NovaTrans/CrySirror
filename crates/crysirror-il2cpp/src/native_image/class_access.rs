// SPDX-License-Identifier: MPL-2.0
//! Track class references as validated metadata slots. A reference cannot be
//! converted to a scalar, used as a host address or reconstructed from a dword.
use super::{Decoder, Emitter, Expression};
use crate::clr::MethodHandle;
use anyhow::{Context, Result, bail, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pointer {
    Null,
    StackAddress(i64),
    Class(u32),
    StaticFields(u32),
    MethodInfo(u32),
    TypeDescriptor(u32),
    ObjectClass{local:u8,owner:u32},
    VirtualMethod{local:u8,owner:u32,slot:usize},
    Bits64(WideValue),
    /// CLR local that holds the domain's opaque instance handle.
    Object {
        local: u8,
        owner: Option<u32>,
    },
    FactoryResult {
        local: u8,
        method: u32,
    },
    GenericObject {
        local: u8,
        slot: u32,
    },
    Vector {
        local: u8,
        element: u32,
    },
    // Deferred Concat<T> over two validated rooted vectors. Its sources
    // are observed again only when a recognized consumer enumerates it.
    Concat {
        first: ReferenceValue,
        second: ReferenceValue,
        element: u32,
    },
    FieldAddress(Address),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WideValue {
    Constant(u64),
    Locals([u8; 2]),
}

impl WideValue {
    pub(super) fn lane(self, index: usize) -> Expression {
        match self {
            Self::Constant(bits) => Expression::constant((bits >> (32 * index)) as i32),
            Self::Locals(slots) => Expression {
                il: vec![0x11, slots[index]],
                depth: 1,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FieldOwner {
    ClassSlot(u32),
    Definition(u32),
    Vector(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Address {
    pub receiver: Option<u8>,
    pub owner: FieldOwner,
    pub offset: u32,
    pub index: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReferenceValue {
    Null,
    Local(u8),
}
impl Pointer {
    pub(super) fn reference(self) -> Option<ReferenceValue> {
        match self {
            Self::Null => Some(ReferenceValue::Null),
            Self::Object { local, .. }
            | Self::FactoryResult { local, .. }
            | Self::GenericObject { local, .. }
            | Self::Vector { local, .. } => Some(ReferenceValue::Local(local)),
            _ => None,
        }
    }

    pub(super) fn address(self, offset: u32) -> Option<Address> {
        match self {
            Self::Object {
                local,
                owner: Some(def),
            } => Some(Address {
                index: None,
                receiver: Some(local),
                owner: FieldOwner::Definition(def),
                offset,
            }),
            Self::Vector { local, element } => Some(Address {
                receiver: Some(local),
                owner: FieldOwner::Vector(element),
                offset,
                index: None,
            }),
            Self::StaticFields(slot) => Some(Address {
                index: None,
                receiver: None,
                owner: FieldOwner::ClassSlot(slot),
                offset,
            }),
            Self::FieldAddress(mut a) => {
                a.offset = a.offset.checked_add(offset)?;
                Some(a)
            }
            _ => None,
        }
    }
}

pub(crate) enum ClassRequest<'a> {
    Load(u32),
    Reference { address: Address, write: bool },
    FloatField { slot: u32, offset: u32 },
    Wide { slot: u32, offset: u32 },
    Initialize { bytes: &'a [u8], pc: u64, slot: u32 },
    Field { slot: u32, offset: u32, width: u8 },
}

pub(crate) enum ClassBinding {
    ClassLoad(MethodHandle),
    LiteralLoad {
        method: MethodHandle,
        owner: u32,
    },
    MethodLoad(MethodHandle),
    DescriptorLoad(MethodHandle),
    Initialize(crate::class_init::Guard, MethodHandle),
    Field(u32),
    Wide(Option<crate::class_statics::WideField>),
    Reference {
        method: MethodHandle,
        owner: Option<u32>,
        element: Option<u32>,
    },
}

impl Decoder<'_> {
    pub(super) fn tag_pointer(&mut self, reg: usize, ptr: Pointer) -> Result<()> {
        self.write(reg, Expression::constant(0))?;
        if let Pointer::Bits64(value) = ptr {
            self.regs[reg] = Some(value.lane(0));
        } else if !matches!(ptr, Pointer::Null) {
            self.regs[reg] = None;
        }
        self.pointers[reg] = Some(ptr);
        Ok(())
    }
}

impl Emitter<'_> {
    pub(super) fn emit_method(&mut self, handle: &MethodHandle) {
        self.body.code.push(0x28);
        self.body.code.extend(handle.token.to_le_bytes());
    }

    fn capture_field(&mut self, token: u32) -> Result<Expression> {
        let local = self.body.locals;
        self.body.locals = local
            .checked_add(1)
            .context("static load temporary budget")?;
        self.body.code.push(0x7e);
        self.body.code.extend(token.to_le_bytes());
        self.body.code.extend([0x13, local]);
        self.body.depth = self.body.depth.max(1);
        Ok(Expression {
            il: vec![0x11, local],
            depth: 1,
        })
    }

    pub(super) fn consume_barrier(&mut self, d: &mut Decoder<'_>, va: u64) -> Result<bool> {
        if d.i386.is_some() || !self.resolver.is_barrier(va) {
            return Ok(false);
        }
        let Some((written, value)) = d.barrier_store.take() else {
            bail!("write barrier has no preceding traced store")
        };
        let operand = d.pointers[1].and_then(|p| p.address(0));
        ensure!(
            operand == Some(written) && d.pointers[2].and_then(Pointer::reference) == Some(value),
            "write barrier arguments disagree with traced store"
        );
        Ok(true)
    }
    pub(super) fn class_access(&mut self, d: &mut Decoder<'_>) -> Result<bool> {
        let start = d.pc;
        let bytes = &d.input[start..];
        let pc = d.native_entry + start as u64;
        let image_base = d.native_entry - u64::from(self.rva);
        if bytes.starts_with(&[0x83, 0x3d])
            && let Some((
                Address {
                    owner: FieldOwner::ClassSlot(slot),
                    offset: 0,
                    receiver: None,
                    index: None,
                },
                _,
            )) = d.barrier_store
            && let Some(consumed) = self
                .resolver
                .inline_static_barrier(u32::try_from(pc - image_base)?, slot)?
        {
            // The CLR store already updated the reference root. Either native
            // branch leaves a different set of volatile values at the join.
            for reg in [0, 1, 2, 8] {
                d.regs[reg] = None;
                d.low[reg] = None;
                d.pointers[reg] = None;
            }
            d.rip_argument = None;
            d.barrier_store = None;
            d.pc += consumed;
            return Ok(true);
        }
        if bytes.starts_with(&[0xf2, 0x0f, 0x11])
            && let Some(&m) = bytes.get(3)
        {
            let xmm = usize::from((m >> 3) & 7);
            let value = d
                .xmm_low
                .get(xmm)
                .copied()
                .flatten()
                .context("undefined MOVSD store source")?;
            if m & 0xc7 == 0x44 && bytes.get(4) == Some(&0x24) {
                d.store_stack_wide(*bytes.get(5).context("truncated XMM spill")? as i8, value)?;
                d.pc += 6;
                return Ok(true);
            }
            if m >> 6 == 0
                && !matches!(m & 7, 4 | 5)
                && let Some(Pointer::StaticFields(slot)) = d.pointers[usize::from(m & 7)]
            {
                let ClassBinding::Wide(Some(field)) = self
                    .resolver
                    .class(ClassRequest::FloatField { slot, offset: 0 })?
                else {
                    bail!("expected Double static field")
                };
                self.body.code.extend(value.lane(0).il);
                self.body.code.extend(value.lane(1).il);
                self.emit_method(&field.write);
                self.body.depth = self.body.depth.max(2);
                d.pc += 4;
                return Ok(true);
            }
        }
        // Compare a spilled low byte, load a class's statics without disturbing
        // flags, then SETE DL. Both equality cases store a real scalar result.
        if bytes.starts_with(&[0x80, 0x7c, 0x24])
            && bytes.get(5..7) == Some(&[0x48, 0x8b])
            && bytes.get(7).is_some_and(|m| m >> 6 == 2 && m & 7 != 4)
            && bytes.get(8..15) == Some(&[0xb8, 0, 0, 0, 0x0f, 0x94, 0xc2])
        {
            let disp = i64::from(bytes[3] as i8);
            let original = d
                .win_stack
                .read(disp - i64::from(d.stack_bytes))?
                .binary(Expression::constant(255), 0x5f)?;
            let mov = bytes[7];
            let Some(Pointer::Class(slot)) = d.pointers[usize::from(mov & 7)] else {
                bail!("SETcc interleaved load requires a class")
            };
            d.tag_pointer(usize::from(mov >> 3 & 7), Pointer::StaticFields(slot))?;
            self.body.depth = self.body.depth.max(original.depth.max(2));
            let local = self.body.locals;
            self.body.locals = local.checked_add(1).context("SETcc local budget")?;
            self.body.code.extend([0x16, 0x13, local]);
            self.body.code.extend(original.il);
            self.body
                .code
                .extend(Expression::constant(bytes[4].into()).il);
            self.body.code.extend([0x40, 3, 0, 0, 0, 0x17, 0x13, local]);
            d.pointers[2] = None;
            d.regs[2] = None;
            d.low[2] = Some(Expression {
                il: vec![0x11, local],
                depth: 1,
            });
            d.pc += 15;
            return Ok(true);
        }
        // Only the scalar low 64 bits are modeled. Packed operations and
        // writes to Windows callee-saved XMM6..15 need a separate ABI path.
        if matches!(bytes.get(..3), Some([0xf2 | 0xf3, 0x0f, 0x10]))
            && bytes.get(3).is_some_and(|m| m & 0xc7 == 5)
        {
            let xmm = usize::from((bytes[3] >> 3) & 7);
            ensure!(
                xmm < d.xmm_low.len(),
                "unpreserved nonvolatile scalar XMM register"
            );
            let relative = i32::from_le_bytes(
                bytes
                    .get(4..8)
                    .context("truncated movsd literal")?
                    .try_into()?,
            );
            let rva = u32::try_from(
                i64::from(self.rva) + i64::try_from(start + 8)? + i64::from(relative),
            )?;
            // Legacy MOVSS from memory clears bits 127:32 of the destination.
            let bits = if bytes[0] == 0xf3 {
                u64::from(self.resolver.immutable_dword(rva)?)
            } else {
                self.resolver.immutable_qword(rva)?
            };
            d.xmm_block[xmm]=None;
            d.xmm_low[xmm] = Some(WideValue::Constant(bits));
            d.pc += 8;
            return Ok(true);
        }
        // MOVQ transfers bits without a numeric conversion; preserve NaN
        // payloads and the sign bit of negative zero.
        if bytes.first() == Some(&0x66)
            && matches!(bytes.get(1), Some(0x48 | 0x49))
            && bytes.get(2) == Some(&0x0f)
            && matches!(bytes.get(3), Some(0x6e | 0x7e))
            && bytes.get(4).is_some_and(|m| m >> 6 == 3)
        {
            let xmm = usize::from(bytes[4] >> 3 & 7);
            ensure!(xmm < d.xmm_low.len(), "untracked nonvolatile XMM register");
            let reg = usize::from((bytes[1] & 1) * 8 + (bytes[4] & 7));
            if bytes[3] == 0x7e {
                let bits = d.xmm_low[xmm].context("undefined scalar MOVQ source")?;
                d.tag_pointer(reg, Pointer::Bits64(bits))?;
            } else {
                let bits = match d.pointers[reg] {
                    Some(Pointer::Bits64(value)) => value,
                    Some(Pointer::Null) => WideValue::Constant(0),
                    _ => bail!("MOVQ source requires a complete scalar qword"),
                };
                d.xmm_block[xmm]=None;
            d.xmm_low[xmm] = Some(bits);
            }
            d.pc += 5;
            return Ok(true);
        }
        // Generated static array assignments may add a constant to static_fields
        // before the write and before passing the same address to the barrier.
        if bytes.len() >= 4
            && matches!(bytes[0], 0x48 | 0x49)
            && bytes[1] == 0x83
            && bytes[2] & 0xf8 == 0xc0
        {
            let reg = usize::from(bytes[2] & 7) + usize::from(bytes[0] & 1) * 8;
            if let Some(ptr @ (Pointer::StaticFields(_) | Pointer::FieldAddress(_))) =
                d.pointers[reg]
            {
                let offset = u32::try_from(i32::from(bytes[3] as i8))
                    .context("negative managed field displacement")?;
                let address = ptr
                    .address(offset)
                    .context("managed field address overflow")?;
                d.tag_pointer(reg, Pointer::FieldAddress(address))?;
                d.pc += 4;
                return Ok(true);
            }
        }
        let prefix = usize::from(bytes.first() == Some(&0x41));
        if matches!(bytes.get(prefix), Some(0xf6 | 0x83))
            && bytes.get(prefix + 1).is_some_and(|m| m >> 6 == 2)
        {
            let reg = usize::from(bytes[prefix + 1] & 7) + 8 * prefix;
            if let Some(Pointer::Class(slot)) = d.pointers[reg] {
                let ClassBinding::Initialize(guard, action) = self
                    .resolver
                    .class(ClassRequest::Initialize { bytes, pc, slot })?
                else {
                    bail!("expected class initialization guard")
                };
                ensure!(guard.class_register == reg, "class guard operand mismatch");
                if let Some((_, address)) = guard.reload {
                    ensure!(
                        address == image_base + u64::from(slot),
                        "class guard reloads a different slot"
                    );
                }
                ensure!(
                    d.stack_bytes % 16 == 8
                        && d.stack_bytes - d.saved.last().map_or(0, |s| s.0) >= 32,
                    "invalid Windows x64 class initializer call frame"
                );
                self.emit_method(&action);
                for r in crate::class_init::VOLATILE {
                    d.pointers[r] = None;
                    d.regs[r] = None;
                    d.low[r] = None;
                }
                d.clobber_outgoing(0);
                d.rip_argument = None;
                if let Some((r, _)) = guard.reload {
                    d.tag_pointer(r, Pointer::Class(slot))?;
                }
                d.pc += guard.consumed;
                return Ok(true);
            }
        }

        let word = bytes.first() == Some(&0x66);
        // Only the 16-bit register-to-memory MOV is decoded with this prefix.
        if word && bytes.get(1)!=Some(&0x89) {return Ok(false)}
        let mut pos = usize::from(word);
        let rex = if matches!(bytes.get(pos), Some(0x40..=0x4f)) {
            pos += 1;
            bytes[0]
        } else {
            0
        };
        let Some(&op) = bytes.get(pos) else {
            return Ok(false);
        };
        if matches!(rex, 0x48 | 0x49) && (0xb8..=0xbf).contains(&op) {
            let bits = u64::from_le_bytes(
                bytes
                    .get(pos + 1..pos + 9)
                    .context("truncated movabs")?
                    .try_into()?,
            );
            let reg = usize::from(op - 0xb8) + usize::from(rex & 1) * 8;
            d.tag_pointer(reg, Pointer::Bits64(WideValue::Constant(bits)))?;
            d.pc += pos + 9;
            return Ok(true);
        }
        let wide_zx=op==0x0f && bytes.get(pos+1)==Some(&0xb7);
        let zx = wide_zx || (op == 0x0f && bytes.get(pos + 1) == Some(&0xb6));
        if zx {
            pos += 1;
        }
        if !zx && !matches!(op, 0x39 | 0x8b | 0x89 | 0x80 | 0x88 | 0xc6 | 0xc7 | 0x8a | 0x8d) {
            return Ok(false);
        }
        let Some(&m) = bytes.get(pos + 1) else {
            return Ok(false);
        };
        let reg = usize::from((m >> 3) & 7) + usize::from((rex & 4) << 1);
        let base = usize::from(m & 7) + usize::from((rex & 1) << 3);
        pos += 2;
        if rex & 8 != 0 && op == 0x8b && m & 0xc7 == 5 {
            let end = pos + 4;
            let disp = i32::from_le_bytes(
                bytes
                    .get(pos..end)
                    .context("truncated class load")?
                    .try_into()?,
            );
            let rva = u32::try_from(i64::from(self.rva) + (start + end) as i64 + i64::from(disp))?;
            let (action, ptr) = match self.resolver.class(ClassRequest::Load(rva))? {
                ClassBinding::LiteralLoad { method, owner } => {
                    self.emit_method(&method);
                    let local = self.spill_scalar()?;
                    self.body.depth = self.body.depth.max(1);
                    d.tag_pointer(
                        reg,
                        Pointer::Object {
                            local,
                            owner: Some(owner),
                        },
                    )?;
                    d.pc += end;
                    return Ok(true);
                }
                ClassBinding::ClassLoad(action) => (action, Pointer::Class(rva)),
                ClassBinding::DescriptorLoad(action) => (action,Pointer::TypeDescriptor(rva)),
                ClassBinding::MethodLoad(action) => (action, Pointer::MethodInfo(rva)),
                _ => bail!("expected registered metadata load"),
            };
            self.emit_method(&action);
            d.tag_pointer(reg, ptr)?;
            d.pc += end;
            return Ok(true);
        }
        if word && (m >> 6 == 3 || !matches!(d.pointers[base],Some(Pointer::StaticFields(_) | Pointer::Object{..}))) {return Ok(false)}
        if m >> 6 == 3 {
            if rex & 8 != 0 && matches!(op, 0x8b | 0x89) {
                let (src, dst) = if op == 0x8b { (base, reg) } else { (reg, base) };
                if let Some(ptr) = d.pointers[src] {
                    d.tag_pointer(dst, ptr)?;
                    d.pc += pos;
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        if m & 7 == 4 || (m >> 6 == 0 && m & 7 == 5) {
            return Ok(false);
        }
        let pointer = d.pointers[base];
        if matches!(pointer,Some(Pointer::StackAddress(_))) {return Ok(false)}
        let scalar_lea = op == 0x8d
            && rex & 8 == 0
            && matches!(pointer, None | Some(Pointer::Null | Pointer::Bits64(_)));
        if pointer.is_none() && !scalar_lea {
            return Ok(false);
        }
        ensure!(rex & 2 == 0, "unexpected indexed class operand");
        let disp = match m >> 6 {
            0 => 0,
            1 => {
                pos += 1;
                i32::from(*bytes.get(pos - 1).context("truncated class offset")? as i8)
            }
            _ => {
                pos += 4;
                i32::from_le_bytes(
                    bytes
                        .get(pos - 4..pos)
                        .context("truncated class offset")?
                        .try_into()?,
                )
            }
        };
        if scalar_lea {
            // A 32-bit LEA just adds the low word and displacement, including
            // when XOR produced zero. It never reads memory or object fields.
            let value = d.read(base)?.binary(Expression::constant(disp), 0x58)?;
            d.write(reg, value)?;
            d.pc += pos;
            return Ok(true);
        }
        let ptr = pointer.context("missing class operand")?;
        if rex & 8 != 0 && op == 0x8b {
            match ptr {
                Pointer::Object{local,owner:Some(owner)} if disp==0 => {
                    d.tag_pointer(reg, Pointer::ObjectClass{local,owner})?;
                    d.pc+=pos;
                    return Ok(true)
                }
                Pointer::ObjectClass{local,owner} if disp>=0x140 && (disp-0x140)%16==0 => {
                    d.tag_pointer(reg, Pointer::VirtualMethod{local,owner,slot:((disp-0x140)/16) as usize})?;
                    d.pc+=pos;
                    return Ok(true)
                }
                _=>()
            }
        }
        if let Pointer::Class(slot) = ptr {
            ensure!(
                rex & 8 != 0 && op == 0x8b && disp == 0xb8,
                "unsupported IL2CPP class member at {disp:#x}"
            );
            d.tag_pointer(reg, Pointer::StaticFields(slot))?;
            d.pc += pos;
            return Ok(true);
        }
        if rex & 8 != 0
            && matches!(op, 0x8b | 0x89 | 0xc7)
            && let Some(Address {
                owner: FieldOwner::ClassSlot(slot),
                offset,
                receiver: None,
                index: None,
            }) = ptr.address(disp.try_into()?)
        {
            let ClassBinding::Wide(fields) =
                self.resolver.class(ClassRequest::Wide { slot, offset })?
            else {
                bail!("expected a static qword field binding")
            };
            if let Some(field) = fields {
                if op == 0x8b {
                    let mut locals = [0; 2];
                    for (local, read) in locals.iter_mut().zip(&field.read) {
                        self.emit_method(read);
                        *local = self.spill_scalar()?;
                    }
                    d.tag_pointer(reg, Pointer::Bits64(WideValue::Locals(locals)))?;
                } else {
                    let bits = if op == 0xc7 {
                        ensure!(reg == 0, "invalid immediate qword store");
                        let imm = i32::from_le_bytes(
                            bytes
                                .get(pos..pos + 4)
                                .context("truncated qword store")?
                                .try_into()?,
                        );
                        pos += 4;
                        WideValue::Constant(imm as i64 as u64)
                    } else {
                        match d.pointers[reg] {
                            Some(Pointer::Bits64(bits)) => bits,
                            Some(Pointer::Null) => WideValue::Constant(0),
                            _ => bail!("missing full 64-bit value for static store"),
                        }
                    };
                    self.body.code.extend(bits.lane(0).il);
                    self.body.code.extend(bits.lane(1).il);
                    self.emit_method(&field.write);
                    self.body.depth = self.body.depth.max(2);
                }
                self.body.depth = self.body.depth.max(1);
                d.pc += pos;
                return Ok(true);
            }
        }
        if rex & 8 != 0 && op == 0x39 {
            let address = ptr.address(disp.try_into()?).context("untyped reference comparison")?;
            let ClassBinding::Reference { method, .. } = self.resolver.class(ClassRequest::Reference { address, write:false })? else {
                bail!("expected reference comparison binding")
            };
            if let Some(local) = address.receiver {self.body.code.extend([0x11,local]);}
            self.emit_method(&method);
            match d.pointers[reg].and_then(Pointer::reference).context("reference comparison needs a managed operand")? {
                ReferenceValue::Null => self.body.code.push(0x16),
                ReferenceValue::Local(local) => self.body.code.extend([0x11,local]),
            }
            self.body.depth=self.body.depth.max(2);
            d.pc+=pos;
            return Ok(true)
        }
        let immediate_null = rex & 8 != 0
            && op == 0xc7
            && reg == 0
            && bytes.get(pos..pos + 4) == Some(&[0, 0, 0, 0]);
        if rex & 8 != 0 && (matches!(op, 0x8d | 0x8b | 0x89) || immediate_null) {
            let address = ptr
                .address(disp.try_into()?)
                .context("unknown managed field owner")?;
            if op == 0x8d {
                d.tag_pointer(reg, Pointer::FieldAddress(address))?;
                d.pc += pos;
                return Ok(true);
            }
            let write = op == 0x89 || immediate_null;
            let ClassBinding::Reference {
                method,
                owner,
                element,
            } = self
                .resolver
                .class(ClassRequest::Reference { address, write })?
            else {
                bail!("expected reference field binding")
            };
            if let Some(receiver) = address.receiver {
                self.body.code.extend([0x11, receiver]);
            }
            if write {
                let value = if immediate_null {
                    pos += 4;
                    ReferenceValue::Null
                } else {
                    d.pointers[reg]
                        .and_then(Pointer::reference)
                        .context("reference field store requires a typed reference or null")?
                };
                match value {
                    ReferenceValue::Local(local) => self.body.code.extend([0x11, local]),
                    ReferenceValue::Null => self.body.code.push(0x16),
                }
                self.emit_method(&method);
                d.barrier_store = Some((address, value));
            } else {
                self.emit_method(&method);
                let local = self.body.locals;
                self.body.locals = local
                    .checked_add(1)
                    .context("managed reference temporary budget")?;
                self.body.code.extend([0x13, local]);
                let ptr = element.map_or(Pointer::Object { local, owner }, |element| {
                    Pointer::Vector { local, element }
                });
                d.tag_pointer(reg, ptr)?;
            }
            self.body.depth = self.body.depth.max(2);
            d.pc += pos;
            return Ok(true);
        }
        if rex & 8==0 && matches!(op,0x8b|0x0f|0x88)
            && let Some(Address{owner:FieldOwner::Definition(owner),receiver:Some(local),offset,index:None})=ptr.address(disp.try_into()?)
        {
            let width=if wide_zx{2}else if zx || op==0x88{1}else{4};
            let write=op==0x88;
            let handle=self.resolver.scalar_field(owner,offset,width,write)?;
            self.body.code.extend([0x11,local]);
            if write {
                ensure!(rex!=0||reg<4,"high-byte field source");
                let value=d.low_byte(reg)?;
                self.body.depth=self.body.depth.max(1+value.depth);
                self.body.code.extend(value.il);
            }
            self.emit_method(&handle);
            self.body.depth=self.body.depth.max(1);
            if !write{
                let local=self.spill_scalar()?;
                d.write(reg,Expression{il:vec![0x11,local],depth:1})?;
            }
            d.pc+=pos;
            return Ok(true)
        }
        if rex & 8 == 0
            && ((reg == 0 && matches!(op, 0xc6 | 0xc7)) || op == 0x89)
            && let Some(Address {
                owner: FieldOwner::Definition(owner),
                receiver: Some(local),
                offset,
                index: None,
            }) = ptr.address(disp.try_into()?)
        {
            let (value, width, immediate) = if op == 0x89 {
                (d.read(reg)?, if word {2} else {4}, 0)
            } else if op == 0xc6 {
                (
                    Expression::constant(i32::from(
                        *bytes.get(pos).context("short instance byte store")?,
                    )),
                    1u8,
                    1,
                )
            } else {
                (
                    Expression::constant(i32::from_le_bytes(
                        bytes
                            .get(pos..pos + 4)
                            .context("short instance dword store")?
                            .try_into()?,
                    )),
                    4,
                    4,
                )
            };
            let store = self.resolver.scalar_field(owner, offset, width,true)?;
            self.body.code.extend([0x11, local]);
            self.body.depth = self.body.depth.max(1 + value.depth);
            self.body.code.extend(value.il);
            self.emit_method(&store);
            d.pc += pos + immediate;
            return Ok(true);
        }
        if rex & 8 == 0 && op==0x80 && reg==7 && let Some(Address{owner:FieldOwner::Definition(owner),receiver:Some(local),offset,index:None})=ptr.address(disp.try_into()?) {
            let read=self.resolver.scalar_field(owner,offset,1,false)?;
            self.body.code.extend([0x11,local]);
            self.emit_method(&read);
            self.body.code.extend(Expression::constant(i32::from(*bytes.get(pos).context("truncated instance comparison")?)).il);
            self.body.depth=self.body.depth.max(2);
            d.pc+=pos+1;
            return Ok(true)
        }
        let Pointer::StaticFields(slot) = ptr else {
            bail!("unsupported instance field access at {disp:#x}")
        };
        let width = if word || wide_zx {2} else if zx || matches!(op, 0x80 | 0x88 | 0x8a | 0xc6) {
            1
        } else if rex & 8 != 0 {
            8
        } else {
            4
        };
        let ClassBinding::Field(token) = self.resolver.class(ClassRequest::Field {
            slot,
            offset: disp.try_into()?,
            width,
        })?
        else {
            bail!("expected a managed static field")
        };
        match op {
            0x8a | 0x8b | 0x0f => {
                let value = self.capture_field(token)?;
                if op == 0x8a {
                    ensure!(rex != 0 || reg < 4, "unsupported high-byte static load");
                    d.write(reg, value.clone())?;
                    d.regs[reg] = None;
                    d.low[reg] = Some(value);
                } else {
                    d.write(reg, value)?;
                }
            }
            0x80 if reg == 7 => {
                self.body.code.push(0x7e);
                self.body.code.extend(token.to_le_bytes());
                let byte = *bytes.get(pos).context("truncated byte comparison")?;
                pos += 1;
                self.body
                    .code
                    .extend(Expression::constant(i32::from(byte)).il);
                self.body.depth = self.body.depth.max(2);
            }
            0xc6 | 0xc7 | 0x88 | 0x89 => {
                let value = match op {
                    0xc6 if reg == 0 => {
                        pos += 1;
                        Expression::constant(i32::from(
                            *bytes.get(pos - 1).context("truncated byte store")?,
                        ))
                    }
                    0xc7 if reg == 0 => {
                        pos += 4;
                        Expression::constant(i32::from_le_bytes(
                            bytes
                                .get(pos - 4..pos)
                                .context("truncated field store")?
                                .try_into()?,
                        ))
                    }
                    0x88 => {
                        ensure!(rex != 0 || reg < 4, "unsupported high-byte static store");
                        d.low_byte(reg)?
                    }
                    0x89 if word => d.read(reg)?.binary(Expression::constant(65535), 0x5f)?,
                    0x89 => d.read(reg)?,
                    _ => bail!("unsupported static store"),
                };
                self.body.depth = self.body.depth.max(value.depth);
                self.body.code.extend(value.il);
                self.body.code.push(0x80);
                self.body.code.extend(token.to_le_bytes());
            }
            _ => bail!("unsupported managed static field operation {op:#x}"),
        }
        d.pc += pos;
        Ok(true)
    }
}
