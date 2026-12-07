// SPDX-License-Identifier: MPL-2.0
//! Lower Windows i386 and AMD64 scalar methods to checked CLR instructions.
//! All image references are guest RVAs.
mod amd64;
mod class_access;
mod class_cast;
mod vector_access;
pub(crate) use class_access::{ClassBinding, ClassRequest, FieldOwner};
mod i386;
use crate::code::Architecture;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Primitive {
    Void,
    Bool,
    I32,
    U32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StaticSignature {
    pub result: Primitive,
    pub parameters: Vec<Primitive>,
}

use anyhow::{Context, Result, bail, ensure};

#[derive(Clone)]
struct Expression {
    il: Vec<u8>,
    depth: u16,
}

impl Expression {
    fn argument(index: usize) -> Self {
        let il = if index < 4 {
            vec![0x02 + index as u8]
        } else {
            vec![0x0e, index as u8]
        };
        Self { il, depth: 1 }
    }

    fn constant(value: i32) -> Self {
        let mut il = vec![0x20]; // ldc.i4
        il.extend(value.to_le_bytes());
        Self { il, depth: 1 }
    }

    fn binary(mut self, rhs: Self, op: u8) -> Result<Self> {
        ensure!(
            self.il.len() + rhs.il.len() < 4096,
            "scalar expression exceeds lowering budget"
        );
        self.depth = self.depth.max(1 + rhs.depth);
        self.il.extend(rhs.il);
        self.il.push(op);
        Ok(self)
    }
}

pub struct Lifted {
    locals: u8,
    image_operands: Vec<ImageOperand>,
    code: Vec<u8>,
    depth: u16,
}

#[derive(Clone)]
struct SavedRegister {
    scalar: Option<Expression>,
    low: Option<Expression>,
    pointer: Option<class_access::Pointer>,
}

#[derive(Clone)]
struct Decoder<'a> {
    input: &'a [u8],
    i386: Option<i386::Frame>,
    pc: usize,
    regs: [Option<Expression>; 16],
    stack_bytes: u32,
    win_stack: amd64::Stack,
    saved: Vec<(u32, usize, SavedRegister)>,
    native_entry: u64,
    rip_argument: Option<u64>,
    pointers: [Option<class_access::Pointer>; 16],
    frame_saves: Vec<(i64, usize)>,
    xmm_low: [Option<class_access::WideValue>; 6],
    xmm_block: [Option<[Expression;4]>;6],
    barrier_store: Option<(class_access::Address, class_access::ReferenceValue)>,
    low: [Option<Expression>; 16],
}

impl Decoder<'_> {
    fn byte(&mut self) -> Result<u8> {
        let byte = *self.input.get(self.pc).context("truncated scalar method")?;
        self.pc += 1;
        Ok(byte)
    }

    fn imm32(&mut self) -> Result<i32> {
        let b = self
            .input
            .get(self.pc..self.pc + 4)
            .context("truncated immediate")?;
        self.pc += 4;
        Ok(i32::from_le_bytes(b.try_into()?))
    }

    fn read(&self, reg: usize) -> Result<Expression> {
        self.regs[reg]
            .clone()
            .with_context(|| format!("read of undefined 32-bit register {reg}"))
    }

    fn low_byte(&self, reg: usize) -> Result<Expression> {
        if let Some(value) = &self.low[reg] {
            return Ok(value.clone());
        }
        self.read(reg)?.binary(Expression::constant(255), 0x5f)
    }

    fn write(&mut self, reg: usize, value: Expression) -> Result<()> {
        if let Some(f) = &mut self.i386 {
            f.written(reg)?;
        } else {
            ensure!(
                matches!(reg, 0..=2 | 8..=11)
                    || self.saved.iter().any(|(_, saved, _)| *saved == reg)
                    || self.frame_saves.iter().any(|(_, saved)| *saved == reg),
                "write to nonvolatile register {reg}"
            );
        }
        if reg == 1 {
            self.rip_argument = None;
        }
        self.low[reg] = None;
        self.pointers[reg] = None;
        self.regs[reg] = Some(value);
        Ok(())
    }

    fn instruction(&mut self, result: Primitive) -> Result<Option<Lifted>> {
        let first = self.byte()?;
        if self.i386.is_none() && self.stack_move(first)? {
            return Ok(None);
        }
        if self.i386.is_none() {
            let (rex,op)=if matches!(first,0x40..=0x47) {(first,self.input.get(self.pc).copied())}else{(0,Some(first))};
            let next=self.pc+usize::from(rex!=0);
            if op==Some(0x8d) && self.input.get(next).is_some_and(|m|m & 7 ==4 && m>>6<3) {
                self.pc=next;
                let mode=self.byte()?;
                let sib=self.byte()?;
                let base=usize::from(sib&7) + usize::from(rex&1)*8;
                let index=usize::from((sib>>3)&7) + usize::from(rex&2)*4;
                let dest=usize::from((mode>>3)&7)+usize::from(rex&4)*2;
                let displacement=match mode>>6 {
                    0 if sib&7==5=>self.imm32()?,
                    0=>0,1=>i32::from(self.byte()? as i8),_=>self.imm32()?
                };
                let mut value=Expression::constant(displacement);
                if mode>>6!=0 || sib&7!=5 {
                    ensure!(self.pointers[base].is_none(),"scalar LEA requires integer base");
                    value=value.binary(self.read(base)?,0x58)?;
                }
                if index!=4 {
                    ensure!(self.pointers[index].is_none(),"scalar LEA requires integer index");
                    let scaled=self.read(index)?.binary(Expression::constant(1 << (sib>>6)),0x5a)?;
                    value=value.binary(scaled,0x58)?;
                }
                self.write(dest,value)?;
                return Ok(None)
            }
        }
        // REX.R / REX.B extend the ModRM register numbers. A 64-bit write
        // would require a wider value model and is rejected here.
        let (op, r, b) = if self.i386.is_some() {
            if self.i386_instruction(first)? {
                return Ok(None);
            }
            (first, 0, 0)
        } else {
            match first {
                0x40 | 0x41 | 0x44 | 0x45 => (
                    self.byte()?,
                    ((first & 4) * 2) as usize,
                    ((first & 1) * 8) as usize,
                ),
                rex @ (0x48 | 0x4c) if self.input.get(self.pc) == Some(&0x8d) => {
                    self.byte()?;
                    let m = self.byte()?;
                    ensure!(m & 0xc7 == 0x05, "unsupported 64-bit LEA addressing mode");
                    let reg = usize::from(((m >> 3) & 7) | ((rex & 4) << 1));
                    let disp = self.imm32()?;
                    let address = self
                        .native_entry
                        .wrapping_add(self.pc as u64)
                        .wrapping_add_signed(i64::from(disp));
                    // Only a 32-bit register view is read by this frontend. Keep the
                    // low guest VA; any later 64-bit dereference must be translated
                    // explicitly and must not reconstruct a pointer from this value.
                    self.write(reg, Expression::constant(address as i32))?;
                    if reg == 1 {
                        self.rip_argument = Some(address);
                    }
                    return Ok(None);
                }
                0x48 if self
                    .input
                    .get(self.pc)
                    .is_some_and(|op| matches!(op, 0x89 | 0x8b)) =>
                {
                    // Track the low word of a qword register copy. A later
                    // pointer dereference still requires a full-width model.
                    (self.byte()?, 0, 0)
                }
                0x48 => {
                    ensure!(self.byte()? == 0x83, "unsupported REX.W operation");
                    let mode = self.byte()?;
                    ensure!(matches!(mode, 0xec | 0xc4), "unsupported 64-bit operand");
                    let delta = self.byte()?;
                    ensure!(delta < 128, "unsupported signed stack adjustment");
                    self.stack_bytes = if mode == 0xec {
                        self.stack_bytes.checked_add(u32::from(delta))
                    } else {
                        self.stack_bytes.checked_sub(u32::from(delta))
                    }
                    .context("unbalanced native stack adjustment")?;
                    ensure!(
                        self.saved
                            .last()
                            .is_none_or(|(depth, _, _)| *depth <= self.stack_bytes),
                        "stack adjustment discards a saved AMD64 register"
                    );
                    self.win_stack.release(self.stack_bytes);
                    return Ok(None);
                }
                _ => (first, 0, 0),
            }
        };
        match op {
            0x50..=0x5f if self.i386.is_none() && r == 0 => {
                let reg = usize::from(op & 7) + b;
                ensure!(
                    matches!(reg, 3 | 5..=7 | 12..=15),
                    "unsupported AMD64 register save"
                );
                if op < 0x58 {
                    self.stack_bytes = self
                        .stack_bytes
                        .checked_add(8)
                        .context("AMD64 frame overflow")?;
                    self.saved.push((
                        self.stack_bytes,
                        reg,
                        SavedRegister {
                            scalar: self.regs[reg].clone(),
                            low: self.low[reg].clone(),
                            pointer: self.pointers[reg],
                        },
                    ));
                } else {
                    let (depth, saved, value) =
                        self.saved.pop().context("pop outside AMD64 frame")?;
                    ensure!(
                        saved == reg && depth == self.stack_bytes,
                        "mismatched AMD64 register restore"
                    );
                    self.stack_bytes -= 8;
                    self.win_stack.release(self.stack_bytes);
                    self.regs[reg] = value.scalar;
                    self.low[reg] = value.low;
                    self.pointers[reg] = value.pointer;
                }
            }
            0xc2 | 0xc3 => {
                if op == 0xc2 {
                    let pop = u16::from_le_bytes([self.byte()?, self.byte()?]);
                    ensure!(
                        pop == 0,
                        "callee stack cleanup of {pop} bytes is outside the selected ABI"
                    );
                }
                if let Some(f) = &self.i386 {
                    f.can_return()?;
                }
                ensure!(
                    self.stack_bytes == 0 && self.frame_saves.is_empty(),
                    "unbalanced native stack at return"
                );
                let value = match result {
                    Primitive::Void => None,
                    Primitive::Bool => {
                        let low = self.low_byte(0)?;
                        Some(low)
                    }
                    Primitive::I32 | Primitive::U32 => Some(self.read(0)?),
                };
                let (mut code, depth) = value.map_or((Vec::new(), 0), |v| (v.il, v.depth));
                code.push(0x2a);
                return Ok(Some(Lifted {
                    locals: 0,
                    code,
                    depth,
                    image_operands: Vec::new(),
                }));
            }
            0x0f if self.input.get(self.pc) == Some(&0xb6) => {
                self.byte()?;
                let m = self.byte()?;
                ensure!(m >> 6 == 3, "unsupported MOVZX memory source");
                let src = usize::from(m & 7) + b;
                ensure!(first != op || src < 4, "unsupported legacy high-byte MOVZX");
                let dst = usize::from(m >> 3 & 7) + r;
                self.write(dst, self.low_byte(src)?)?;
            }
            0xb8..=0xbf => {
                let v = self.imm32()?;
                let reg = (op - 0xb8) as usize + b;
                self.write(reg, Expression::constant(v))?;
                if self.i386.is_none() && v == 0 {
                    self.pointers[reg] = Some(class_access::Pointer::Null);
                }
            }
            0xb0 if b == 0 => {
                self.pointers[0] = None;
                let v = self.byte()?;
                self.low[0] = Some(Expression::constant(i32::from(v)));
                if let Some(old) = self.regs[0].take() {
                    self.regs[0] = Some(
                        old.binary(Expression::constant(!255), 0x5f)?
                            .binary(Expression::constant(i32::from(v)), 0x60)?,
                    );
                }
            }
            0x8b | 0x89 | 0x33 | 0x31 | 0x03 | 0x01 | 0x2b | 0x29 | 0x0b | 0x09 | 0x23 | 0x21
            | 0x6b | 0x69 | 0x83 | 0x81 => {
                let m = self.byte()?;
                ensure!(m >> 6 == 3, "unsupported native memory operand");
                let ext = (m as usize >> 3) & 7;
                let reg = r + ext;
                let rm = b + (m as usize & 7);
                match op {
                    0x8b => self.write(reg, self.read(rm)?)?,
                    0x89 => self.write(rm, self.read(reg)?)?,
                    0x6b | 0x69 => {
                        let imm = if op == 0x6b {
                            i32::from(self.byte()? as i8)
                        } else {
                            self.imm32()?
                        };
                        self.write(reg, self.read(rm)?.binary(Expression::constant(imm), 0x5a)?)?;
                    }
                    0x83 | 0x81 => {
                        let opcode = match ext {
                            0 => 0x58,
                            1 => 0x60,
                            4 => 0x5f,
                            5 => 0x59,
                            6 => 0x61,
                            _ => bail!("unsupported group-1 integer operation {ext}"),
                        };
                        let imm = if op == 0x83 {
                            i32::from(self.byte()? as i8)
                        } else {
                            self.imm32()?
                        };
                        self.write(
                            rm,
                            self.read(rm)?.binary(Expression::constant(imm), opcode)?,
                        )?;
                    }
                    _ => {
                        let (dst, src) = if op & 2 != 0 { (reg, rm) } else { (rm, reg) };
                        let opcode = match op & !2 {
                            0x31 => 0x61,
                            0x01 => 0x58,
                            0x29 => 0x59,
                            0x09 => 0x60,
                            0x21 => 0x5f,
                            _ => unreachable!(),
                        };
                        let v = if opcode == 0x61 && dst == src {
                            Expression::constant(0)
                        } else {
                            self.read(dst)?.binary(self.read(src)?, opcode)?
                        };
                        self.write(dst, v)?;
                        if self.i386.is_none() && opcode == 0x61 && dst == src {
                            self.pointers[dst] = Some(class_access::Pointer::Null);
                        }
                    }
                }
            }
            _ => bail!("unsupported native opcode {op:#04x}"),
        }
        Ok(None)
    }
}

/// A CIL static field operand whose token is assigned by the destination CLR.
struct ImageOperand {
    offset: usize,
    rva: u32,
    write: bool,
}

/// Each loaded native image has its own mapping into the owning CLR domain.
/// Validate every referenced RVA before publishing any fields from a method.
pub struct ImageRuntime {
    vm: crate::clr::SharedRuntime,
    fields: HashMap<u32, u32>,
    metadata_actions: HashMap<u32, crate::clr::MethodHandle>,
    literal_slots: HashSet<u32>,
    pub(crate) metadata: crate::RuntimeMetadata,
    pub(crate) nonnull: Option<crate::clr::MethodHandle>,
}

impl ImageRuntime {
    pub fn new(config: crate::clr::RuntimeConfig) -> Self {
        Self {
            vm: crate::clr::Runtime::with_game_config(config).into_shared(),
            fields: HashMap::new(),
            metadata_actions: HashMap::new(),
            literal_slots: HashSet::new(),
            metadata: Default::default(),
            nonnull: None,
        }
    }
    pub fn shared_runtime(&self) -> crate::clr::SharedRuntime {
        self.vm.clone()
    }
    pub fn invoke(
        &mut self,
        handle: crate::clr::MethodHandle,
        args: &[crate::clr::Value],
    ) -> crate::clr::Result<Option<crate::clr::Value>> {
        self.vm.lock()?.invoke(handle, args)
    }

    pub(crate) fn guard_literal_slot(&mut self, slot: u32) -> Result<()> {
        ensure!(
            (slot..=slot + 7).all(|b| !self.fields.contains_key(&b)),
            "literal slot aliases scalar storage"
        );
        self.literal_slots.try_reserve(1)?;
        self.literal_slots.insert(slot);
        Ok(())
    }
    pub(crate) fn link_metadata(
        &mut self,
        types: &crate::types::RegisteredTypes,
        slot: u32,
    ) -> Result<CallTarget> {
        let method = match self.metadata_actions.entry(slot) {
            std::collections::hash_map::Entry::Occupied(e) => e.get().clone(),
            std::collections::hash_map::Entry::Vacant(e) => {
                let identity = crate::RuntimeMetadata::describe(types, slot)?;
                ensure!(
                    (slot..=slot + 7).all(|byte| !self.fields.contains_key(&byte)),
                    "metadata slot aliases an existing scalar image byte"
                );
                let metadata = self.metadata.clone();
                let registration = types.registration_id.clone();
                let action = self.vm.lock()?.define_scalar_action(move || {
                    metadata
                        .publish(&registration, slot, &identity)
                        .map_err(|e| crate::clr::Error::Host(e.to_string()))?;
                    Ok(())
                })?;
                e.insert(action.clone());
                action
            }
        };
        // The original thunk returns a pointer. A caller that reads RAX after
        // this form is rejected until it has a typed pointer result.
        Ok(CallTarget {
            method,
            signature: StaticSignature {
                parameters: vec![],
                result: Primitive::Void,
            },
        })
    }

    pub(crate) fn metadata_once(
        &mut self,
        flag: u32,
        methods: &[(crate::clr::MethodHandle, bool)],
        pe: &crysirror_resource::pe::PeData<'_>,
    ) -> Result<crate::clr::MethodHandle> {
        let mut code = vec![0x7e, 0, 0, 0, 0, 0x16, 0x40, 0, 0, 0, 0];
        for (method, returns) in methods {
            code.push(0x28);
            code.extend(method.token.to_le_bytes());
            if *returns {
                code.extend([0x13, 0]);
            }
        }
        code.extend([0x17, 0x80]);
        let write = code.len();
        code.extend([0; 4]);
        let jump = i32::try_from(code.len() - 11)?;
        code[7..11].copy_from_slice(&jump.to_le_bytes());
        code.push(0x2a);
        self.install(
            &StaticSignature {
                result: Primitive::Void,
                parameters: vec![],
            },
            Lifted {
                locals: 1,
                depth: 2,
                code,
                image_operands: vec![
                    ImageOperand {
                        offset: 1,
                        rva: flag,
                        write: false,
                    },
                    ImageOperand {
                        offset: write,
                        rva: flag,
                        write: true,
                    },
                ],
            },
            |rva, write| crate::domain::module_byte(pe, rva, write),
        )
    }

    pub(crate) fn guarded_class(
        &mut self,
        flag: u32,
        metadata: crate::clr::MethodHandle,
        check: crate::clr::MethodHandle,
        init: crate::clr::MethodHandle,
        pe: &crysirror_resource::pe::PeData<'_>,
    ) -> Result<crate::clr::MethodHandle> {
        let mut code = vec![0x7e, 0, 0, 0, 0, 0x16, 0x40, 11, 0, 0, 0, 0x28];
        code.extend(metadata.token.to_le_bytes());
        code.extend([0x17, 0x80]);
        let write = code.len();
        code.extend([0; 4]);
        for method in [check, init] {
            code.push(0x28);
            code.extend(method.token.to_le_bytes());
        }
        code.push(0x2a);
        self.install(
            &StaticSignature {
                result: Primitive::Void,
                parameters: vec![],
            },
            Lifted {
                locals: 0,
                depth: 2,
                code,
                image_operands: vec![
                    ImageOperand {
                        offset: 1,
                        rva: flag,
                        write: false,
                    },
                    ImageOperand {
                        offset: write,
                        rva: flag,
                        write: true,
                    },
                ],
            },
            |rva, write| crate::domain::module_byte(pe, rva, write),
        )
    }

    /// Compile the original metadata initialization guard into the same image
    /// byte cell read by scalar CIL methods in this domain.
    pub(crate) fn set_initialized_byte(
        &mut self,
        rva: u32,
        initial: u8,
    ) -> Result<crate::clr::MethodHandle> {
        self.install(
            &StaticSignature {
                result: Primitive::Void,
                parameters: vec![],
            },
            Lifted {
                locals: 0,
                depth: 1,
                code: vec![0x17, 0x80, 0, 0, 0, 0, 0x2a],
                image_operands: vec![ImageOperand {
                    rva,
                    offset: 2,
                    write: true,
                }],
            },
            |_, _| Ok(initial),
        )
    }

    pub fn install(
        &mut self,
        signature: &StaticSignature,
        mut body: Lifted,
        image_byte: impl Fn(u32, bool) -> Result<u8>,
    ) -> Result<crate::clr::MethodHandle> {
        let initial = body
            .image_operands
            .iter()
            .map(|op| {
                ensure!(
                    !self.metadata_actions.contains_key(&(op.rva & !7))
                        && !self.literal_slots.contains(&(op.rva & !7)),
                    "scalar access aliases a typed metadata slot"
                );
                let byte = image_byte(op.rva, op.write)?;
                self.metadata.bind_scalar_byte(op.rva)?;
                Ok::<_, anyhow::Error>(byte)
            })
            .collect::<Result<Vec<_>>>()?;
        let mut vm = self.vm.lock()?;
        for (op, byte) in body.image_operands.iter().zip(initial) {
            let token = match self.fields.entry(op.rva) {
                std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    *e.insert(vm.define_image_byte(byte)?)
                }
            };
            body.code[op.offset..op.offset + 4].copy_from_slice(&token.to_le_bytes());
        }
        Ok(vm.define_scalar_il_with_locals(
            signature.parameters.len(),
            signature.result != Primitive::Void,
            body.depth,
            body.locals,
            body.code,
        )?)
    }
}

pub(super) struct CallTarget {
    pub method: crate::clr::MethodHandle,
    pub signature: StaticSignature,
}

pub(super) struct ManagedQwordCall {
    pub run: crate::clr::MethodHandle,
    pub read: [crate::clr::MethodHandle; 2],
}

#[derive(Copy, Clone)]
pub(super) enum AllocationType {
    Definition(u32),
    Constructed(u32),
}
#[derive(Clone, Copy)]
pub(super) enum InstanceArgument {
    Descriptor(u32),
    Scalar,
    Class(u32),
    Factory(u32),
    Vector(u32),
}

pub(super) trait Resolver {
    fn closed_static_clear(
        &mut self,
        _va: u64,
        _slot: u32,
    ) -> Result<Option<crate::clr::MethodHandle>> {
        Ok(None)
    }
    fn instance_method(
        &mut self,
        _va: u64,
        _owner: u32,
        _parameters: &[InstanceArgument],
        _virtual_entry: bool,
    ) -> Result<Option<(crate::clr::MethodHandle, Option<u32>)>> {
        Ok(None)
    }
    fn assignable_to(&mut self,_owner:u32,_slot:u32)->Result<bool>{Ok(false)}
    fn reference_comparison(&mut self,_va:u64)->Result<Option<crate::clr::MethodHandle>>{Ok(None)}
    fn descriptor_equality(&mut self,_va:u64)->Result<bool>{Ok(false)}
    fn descriptor_result(&mut self,_va:u64,_slot:u32,_tail:bool)->Result<Option<(crate::clr::MethodHandle,u32)>>{Ok(None)}
    fn unbound_branch_call(&mut self,_site:u32,_target:u64)->Result<Option<crate::clr::MethodHandle>>{Ok(None)}
    fn nonnull_helper(&mut self,_target:u64)->Result<Option<crate::clr::MethodHandle>>{Ok(None)}
    fn ordinary_delegate(&mut self,_va:u64,_owner:u32,_slot:u32)->Result<Option<crate::clr::MethodHandle>>{Ok(None)}
    fn virtual_delegate(&mut self, _va:u64,_delegate:u32,_owner:u32,_slot:usize)->Result<Option<crate::clr::MethodHandle>>{Ok(None)}
    fn virtual_getter(&mut self, _owner: u32, _slot: usize) -> Result<(crate::clr::MethodHandle, u32)> {
        bail!("virtual call requires a registered class")
    }
    fn scalar_field(
        &mut self,
        _owner: u32,
        _offset: u32,
        _width: u8,
        _write:bool,
    ) -> Result<crate::clr::MethodHandle> {
        bail!("no instance field binding")
    }
    fn create_array_pool(
        &mut self,
        _va: u64,
        _method: u32,
    ) -> Result<Option<(crate::clr::MethodHandle, u32)>> {
        Ok(None)
    }
    fn table_constructor(
        &mut self,
        _va: u64,
        _class: u32,
        _method: u32,
    ) -> Result<Option<crate::clr::MethodHandle>> {
        Ok(None)
    }
    fn factory_constructor(
        &mut self,
        _va: u64,
        _class: u32,
        _method: u32,
    ) -> Result<Option<crate::clr::MethodHandle>> {
        Ok(None)
    }
    fn delegate_constructor(
        &mut self,
        _va: u64,
        _class: u32,
        _ctor: u32,
        _target: u32,
    ) -> Result<Option<crate::clr::MethodHandle>> {
        Ok(None)
    }
    fn set_method(
        &mut self,
        _va: u64,
        _class: u32,
        _method: u32,
        _has_item: bool,
    ) -> Result<Option<crate::clr::MethodHandle>> {
        Ok(None)
    }
    fn cold_exception(&mut self,_rva:u32)->Result<Option<crate::clr::MethodHandle>>{Ok(None)}
    fn null_throw_block(&mut self, _rva: u32) -> Result<Option<crate::clr::MethodHandle>> {
        Ok(None)
    }
    fn empty_constructor(&mut self, _va: u64, _class_slot: u32, _method_slot: u32) -> Result<bool> {
        Ok(false)
    }

    fn call(&mut self, va: u64, argument: Option<u64>) -> Result<CallTarget>;
    fn regex_instance(
        &mut self,
        _va: u64,
        _owner: u32,
    ) -> Result<Option<(crate::clr::MethodHandle, bool)>> {
        Ok(None)
    }
    fn managed_qword_call(&mut self, _va: u64) -> Result<Option<ManagedQwordCall>> {
        Ok(None)
    }
    fn constant_interval(
        &mut self,
        _va: u64,
        _arg: u64,
    ) -> Result<Option<(Vec<crate::clr::MethodHandle>, i64)>> {
        Ok(None)
    }
    fn i64_to_f64_bits(&mut self, _va: u64) -> Result<bool> {
        Ok(false)
    }
    fn immutable_dword(&self, _rva: u32) -> Result<u32> {
        bail!("unsupported scalar float constant")
    }
    fn immutable_qword(&self, _rva: u32) -> Result<u64> {
        bail!("no immutable guest data source")
    }
    fn allocator(
        &mut self,
        _va: u64,
        _slot: u32,
    ) -> Result<Option<(crate::clr::MethodHandle, AllocationType)>> {
        Ok(None)
    }
    fn vector_allocator(
        &mut self,
        _va: u64,
        _slot: u32,
    ) -> Result<Option<(crate::clr::MethodHandle, u32)>> {
        Ok(None)
    }
    fn vector_method(
        &mut self,
        _element: u32,
        _op: crate::managed_objects::VectorOp,
    ) -> Result<crate::clr::MethodHandle> {
        bail!("no IL2CPP vector linker")
    }
    fn linq_method(
        &self,
        _va: u64,
        _slot: u32,
    ) -> Result<Option<(crate::managed_objects::VectorOp, u32)>> {
        Ok(None)
    }
    fn literal_initializer(
        &mut self,
        _va: u64,
        _arg: u64,
    ) -> Result<Option<(crate::clr::MethodHandle, u32)>> {
        Ok(None)
    }
    fn vector_element_type(&self, _element: u32) -> Result<crate::UsageIdentity> {
        bail!("no IL2CPP vector element type information")
    }
    fn vector_store(
        &self,
        _rva: u32,
        _bytes: &[u8],
        _array: usize,
        _value: usize,
        _null_guard: bool,
    ) -> Result<crate::vector_code::StoreSequence> {
        bail!("no native array store profile")
    }
    fn inline_static_barrier(&self, _rva: u32, _slot: u32) -> Result<Option<usize>> {
        Ok(None)
    }
    fn is_barrier(&self, _va: u64) -> bool {
        false
    }
    fn empty_array(&mut self, _va: u64, _slot: u32) -> Result<(crate::clr::MethodHandle, u32)> {
        bail!("no registered MethodInfo call resolver")
    }
    fn immediate_return(&mut self, _va: u64) -> Result<bool> {
        Ok(false)
    }
    fn class(&mut self, _request: ClassRequest<'_>) -> Result<ClassBinding> {
        bail!("no IL2CPP class resolver attached")
    }
}

struct CallsOnly<'a>(&'a mut dyn FnMut(u64, Option<u64>) -> Result<CallTarget>);

impl Resolver for CallsOnly<'_> {
    fn call(&mut self, va: u64, argument: Option<u64>) -> Result<CallTarget> {
        (self.0)(va, argument)
    }
}

struct Emitter<'a> {
    reference_result: Option<u32>,
    resolver: &'a mut dyn Resolver,
    body: Lifted,
    // Reject a branch into bytes already decoded as another instruction.
    owners: Vec<Option<usize>>,
    work: usize,
    rva: u32,
}

impl Emitter<'_> {
    fn instruction_span(&mut self, start: usize, end: usize) -> Result<()> {
        for owner in self
            .owners
            .get_mut(start..end)
            .context("instruction outside native body")?
        {
            ensure!(
                owner.is_none() || *owner == Some(start),
                "overlapping instruction at native offset {start:#x}"
            );
            *owner = Some(start);
        }
        Ok(())
    }

    fn field(&mut self, d: &Decoder<'_>, disp: i32, write: bool) -> Result<()> {
        let target = if d.i386.is_some() {
            // mod=00 / r/m=101 is an absolute 32-bit VA in legacy mode.
            i64::from(disp as u32) - i64::try_from(d.native_entry - u64::from(self.rva))?
        } else {
            i64::from(self.rva) + d.pc as i64 + i64::from(disp)
        };
        self.body.code.push(if write { 0x80 } else { 0x7e });
        self.body.image_operands.push(ImageOperand {
            offset: self.body.code.len(),
            rva: u32::try_from(target).context("RIP-relative byte outside guest address space")?,
            write,
        });
        self.body.code.extend([0; 4]);
        Ok(())
    }

    fn direct_call(&mut self, d: &mut Decoder<'_>) -> Result<()> {
        let start = d.pc;
        d.byte()?;
        let disp = d.imm32()?;
        let target = d
            .native_entry
            .wrapping_add(d.pc as u64)
            .wrapping_add_signed(i64::from(disp));
        let target = if d.i386.is_some() {
            u64::from(target as u32)
        } else {
            target
        };
        if let Some(value)=d.pointers[1].and_then(class_access::Pointer::reference)
            && let Some(check)=self.resolver.nonnull_helper(target)?
        {
            self.reference_value(value);
            self.body.depth=self.body.depth.max(1);
            self.emit_method(&check);
            // The complete non-null path touches only RSP and flags.
            ensure!(d.stack_bytes%16==8 && d.stack_bytes-d.saved.last().map_or(0,|s|s.0)>=32,"invalid null-check frame");
            return self.instruction_span(start,d.pc)
        }
        if d.i386.is_none() && let Some(a)=d.pointers[1].and_then(class_access::Pointer::reference)
            && let Some(b)=d.pointers[2].and_then(class_access::Pointer::reference)
            && let Some(handle)=self.resolver.reference_comparison(target)?
        {
            self.reference_value(a);self.reference_value(b);
            self.body.depth=self.body.depth.max(2);
            self.vector_call_frame(d)?;
            d.xmm_low.fill(None);
            self.emit_method(&handle);
            let local=self.spill_scalar()?;
            d.low[0]=Some(Expression{il:vec![0x11,local],depth:1});
            return self.instruction_span(start,d.pc)
        }
        if let Some(class_access::Pointer::TypeDescriptor(slot))=d.pointers[1] && d.pointers[2]==Some(class_access::Pointer::Null) {
            if d.pointers[8]==Some(class_access::Pointer::Null) && self.resolver.descriptor_equality(target)? {
                // A resolved Il2CppType pointer cannot equal IntPtr.Zero.
                self.vector_call_frame(d)?;
                d.xmm_low.fill(None);
                d.low[0]=Some(Expression::constant(0));
                return self.instruction_span(start,d.pc)
            }
            if let Some((method,owner))=self.resolver.descriptor_result(target,slot,false)? {
                self.vector_call_frame(d)?;
                d.xmm_low.fill(None);
                self.emit_method(&method);
                let local=self.spill_scalar()?;
                d.tag_pointer(0,class_access::Pointer::Object{local,owner:Some(owner)})?;
                return self.instruction_span(start,d.pc)
            }
        }
        if d.i386.is_none()
            && let Some(class_access::Pointer::Object {
                local,
                owner: Some(owner),
            }) = d.pointers[1]
            && let Some((method, is_match)) = self.resolver.regex_instance(target, owner)?
        {
            let text = d.pointers[2]
                .and_then(class_access::Pointer::reference)
                .context("missing managed Regex string argument")?;
            let hidden = if is_match { 8 } else { 9 };
            ensure!(
                d.pointers[hidden] == Some(class_access::Pointer::Null),
                "unexpected Regex MethodInfo argument"
            );
            self.body.code.extend([0x11, local]);
            match text {
                class_access::ReferenceValue::Null => self.body.code.push(0x16),
                class_access::ReferenceValue::Local(local) => self.body.code.extend([0x11, local]),
            }
            self.body.depth = self.body.depth.max(2);
            if !is_match {
                let options = d.read(8)?;
                self.body.depth = self.body.depth.max(2 + options.depth);
                self.body.code.extend(options.il);
            }
            self.vector_call_frame(d)?;
            d.xmm_low.fill(None);
            self.emit_method(&method);
            if is_match {
                let local = self.spill_scalar()?;
                d.write(
                    0,
                    Expression {
                        il: vec![0x11, local],
                        depth: 1,
                    },
                )?;
            }
            return self.instruction_span(start, d.pc);
        }
        if let Some(class_access::Pointer::Object{local,owner:Some(delegate)})=d.pointers[1]
            && let Some(class_access::Pointer::MethodInfo(slot))=d.pointers[8]
            && let Some(receiver)=d.pointers[2].and_then(class_access::Pointer::reference)
            && d.pointers[9]==Some(class_access::Pointer::Null)
            && let Some(handle)=self.resolver.ordinary_delegate(target,delegate,slot)?
        {
            self.body.code.extend([0x11,local]);
            self.reference_value(receiver); self.body.depth=self.body.depth.max(2);
            self.vector_call_frame(d)?; d.xmm_low.fill(None);
            self.emit_method(&handle);
            return self.instruction_span(start,d.pc)
        }
        if let Some(class_access::Pointer::Object{local,owner:Some(delegate)})=d.pointers[1]
            && let Some(class_access::Pointer::VirtualMethod{local:receiver,owner,slot})=d.pointers[8]
            && d.pointers[2].and_then(class_access::Pointer::reference)==Some(class_access::ReferenceValue::Local(receiver))
            && d.pointers[9]==Some(class_access::Pointer::Null)
            && let Some(handle)=self.resolver.virtual_delegate(target,delegate,owner,slot)?
        {
            self.body.code.extend([0x11,local,0x11,receiver]);
            self.body.depth=self.body.depth.max(2);
            self.vector_call_frame(d)?;
            d.xmm_low.fill(None);
            self.emit_method(&handle);
            return self.instruction_span(start,d.pc)
        }
        if let Some(arg) = d.rip_argument
            && let Some((method, owner)) = self.resolver.literal_initializer(target, arg)?
        {
            self.emit_method(&method);
            let local = self.spill_scalar()?;
            self.body.depth = self.body.depth.max(1);
            self.vector_call_frame(d)?;
            d.tag_pointer(
                0,
                class_access::Pointer::Object {
                    local,
                    owner: Some(owner),
                },
            )?;
            return self.instruction_span(start, d.pc);
        }
        if d.pointers[1] == Some(class_access::Pointer::Null)
            && let Some(callee) = self.resolver.managed_qword_call(target)?
        {
            self.vector_call_frame(d)?;
            self.emit_method(&callee.run);
            let mut words = [0; 2];
            for (local, get) in words.iter_mut().zip(&callee.read) {
                self.emit_method(get);
                *local = self.spill_scalar()?;
            }
            self.body.depth = self.body.depth.max(1);
            d.tag_pointer(
                0,
                class_access::Pointer::Bits64(class_access::WideValue::Locals(words)),
            )?;
            return self.instruction_span(start, d.pc);
        }
        if let Some(class_access::WideValue::Constant(arg)) = d.xmm_low[0]
            && d.pointers[2] == Some(class_access::Pointer::Null)
            && let Some((actions, ticks)) = self.resolver.constant_interval(target, arg)?
        {
            self.vector_call_frame(d)?;
            for method in actions {
                self.emit_method(&method);
            }
            d.tag_pointer(
                0,
                class_access::Pointer::Bits64(class_access::WideValue::Constant(ticks as u64)),
            )?;
            return self.instruction_span(start, d.pc);
        }
        if let Some(class_access::Pointer::Bits64(bits)) = d.pointers[1]
            && self.resolver.i64_to_f64_bits(target)?
        {
            self.vector_call_frame(d)?;
            d.xmm_low[0] = Some(bits);
            return self.instruction_span(start, d.pc);
        }
        if let Some(class_access::Pointer::MethodInfo(slot)) = d.pointers[8]
            && let Some((method, _owner)) = self.resolver.create_array_pool(target, slot)?
        {
            let length = d.read(1)?;
            let capacity = d.read(2)?;
            self.body.depth = self.body.depth.max(length.depth).max(1 + capacity.depth);
            self.body.code.extend(length.il);
            self.body.code.extend(capacity.il);
            self.vector_call_frame(d)?;
            d.xmm_low.fill(None);
            self.emit_method(&method);
            let local = self.spill_scalar()?;
            d.tag_pointer(
                0,
                class_access::Pointer::FactoryResult {
                    local,
                    method: slot,
                },
            )?;
            return self.instruction_span(start, d.pc);
        }
        if self.linq_call(d, target)? {
            return self.instruction_span(start, d.pc);
        }
        if let Some(class_access::Pointer::Class(slot)) = d.pointers[1]
            && let Some((method, element)) = self.resolver.vector_allocator(target, slot)?
        {
            let length = d.read(2)?;
            self.body.depth = self.body.depth.max(length.depth);
            self.body.code.extend(length.il);
            self.vector_call(d, &method, element)?;
            return self.instruction_span(start, d.pc);
        }
        if let Some(class_access::Pointer::MethodInfo(slot)) = d.pointers[1] {
            let (method, element) = self.resolver.empty_array(target, slot)?;
            self.vector_call(d, &method, element)?;
            return self.instruction_span(start, d.pc);
        }
        if let Some(class_access::Pointer::GenericObject { local, slot }) = d.pointers[1] {
            if let Some(class_access::Pointer::MethodInfo(info)) = d.pointers[9]
                && let Some(factor) = d.xmm_low[2]
                && let Some(method) = self.resolver.table_constructor(target, slot, info)?
            {
                let capacity = d.read(2)?;
                self.body.code.extend([0x11, local]);
                self.body.depth = self.body.depth.max(1 + capacity.depth).max(3);
                self.body.code.extend(capacity.il);
                self.body.code.extend(factor.lane(0).il);
                self.vector_call_frame(d)?;
                d.xmm_low.fill(None);
                self.emit_method(&method);
                return self.instruction_span(start, d.pc);
            }
            if let Some(receiver) = d.pointers[2].and_then(|p| p.reference())
                && let Some(class_access::Pointer::MethodInfo(function)) = d.pointers[8]
                && let Some(class_access::Pointer::MethodInfo(ctor)) = d.pointers[9]
                && let Some(method) = self
                    .resolver
                    .delegate_constructor(target, slot, ctor, function)?
            {
                self.body.code.extend([0x11, local]);
                self.reference_value(receiver);
                self.body.depth = self.body.depth.max(2);
                self.vector_call_frame(d)?;
                d.xmm_low.fill(None);
                self.emit_method(&method);
                return self.instruction_span(start, d.pc);
            }
            if let Some(factory) = d.pointers[2].and_then(|p| p.reference())
                && let Some(class_access::Pointer::MethodInfo(info)) = d.pointers[8]
                && let Some(method) = self.resolver.factory_constructor(target, slot, info)?
            {
                self.body.code.extend([0x11, local]);
                self.reference_value(factory);
                self.body.depth = self.body.depth.max(2);
                self.vector_call_frame(d)?;
                d.xmm_low.fill(None);
                self.emit_method(&method);
                return self.instruction_span(start, d.pc);
            }
            let binding = match (d.pointers[2], d.pointers[8]) {
                (Some(class_access::Pointer::MethodInfo(info)), _) => self
                    .resolver
                    .set_method(target, slot, info, false)?
                    .map(|m| (m, None)),
                (Some(item), Some(class_access::Pointer::MethodInfo(info)))
                    if item.reference().is_some() =>
                {
                    self.resolver
                        .set_method(target, slot, info, true)?
                        .map(|m| (m, item.reference()))
                }
                _ => None,
            };
            if let Some((method, item)) = binding {
                self.body.code.extend([0x11, local]);
                self.body.depth = self.body.depth.max(if item.is_some() { 2 } else { 1 });
                match item {
                    Some(class_access::ReferenceValue::Null) => self.body.code.push(0x16),
                    Some(class_access::ReferenceValue::Local(n)) => {
                        self.body.code.extend([0x11, n])
                    }
                    None => (),
                }
                self.vector_call_frame(d)?;
                d.xmm_low.fill(None);
                self.emit_method(&method);
                if item.is_some() {
                    let n = self.spill_scalar()?;
                    d.write(
                        0,
                        Expression {
                            il: vec![0x11, n],
                            depth: 1,
                        },
                    )?;
                }
                return self.instruction_span(start, d.pc);
            }
        }
        if let Some(class_access::Pointer::GenericObject { slot, .. }) = d.pointers[1]
            && let Some(class_access::Pointer::MethodInfo(method)) = d.pointers[2]
            && self.resolver.empty_constructor(target, slot, method)?
        {
            // This receiver came directly from a successful allocation. The verified
            // constructor tests it and tail-calls the registered empty Object ctor.
            self.vector_call_frame(d)?;
            return self.instruction_span(start, d.pc);
        }
        let allocated = if let Some(class_access::Pointer::Class(slot)) = d.pointers[1] {
            self.resolver.allocator(target, slot)?
        } else {
            None
        };
        if matches!(d.pointers[1], Some(class_access::Pointer::Object { .. }))
            && self.resolver.immediate_return(target)?
        {
            // The registered native entry consists solely of RET/RET 0. Its
            // machine-level effect preserves every register, including RAX.
            ensure!(
                d.stack_bytes % 16 == 8 && d.stack_bytes - d.saved.last().map_or(0, |s| s.0) >= 32,
                "invalid Windows x64 call frame"
            );
            return self.instruction_span(start, d.pc);
        }
        if let Some(class_access::Pointer::Object {
            local,
            owner: Some(owner),
        }) = d.pointers[1]
        {
            use class_access::Pointer;
            let mut parameters = Vec::new();
            let mut operands = Vec::new();
            for reg in [2, 8, 9] {
                match d.pointers[reg] {
                    Some(Pointer::Null) => break,
                    Some(Pointer::Object {
                        local,
                        owner: Some(ty),
                    }) => {
                        operands.push(Expression {
                            il: vec![0x11, local],
                            depth: 1,
                        });
                        parameters.push(InstanceArgument::Class(ty));
                    }
                    Some(Pointer::Vector{local,element})=>{
                        operands.push(Expression{il:vec![0x11,local],depth:1});
                        parameters.push(InstanceArgument::Vector(element));
                    }
                    Some(Pointer::FactoryResult { local, method }) => {
                        operands.push(Expression {
                            il: vec![0x11, local],
                            depth: 1,
                        });
                        parameters.push(InstanceArgument::Factory(method));
                    }
                    None if d.regs[reg].is_some() => {
                        operands.push(d.read(reg)?);
                        parameters.push(InstanceArgument::Scalar);
                    }
                    _ => break,
                }
            }
            let mut hidden_null=parameters.len()<3 && d.pointers[[2,8,9][parameters.len()]]==Some(Pointer::Null);
            if parameters.len()==3 {
                for slot in 4..Architecture::MAX_SCALAR_ARGS {
                    let at=8*slot as i64 - i64::from(d.stack_bytes);
                    if d.win_stack.is_zero_qword(at) {hidden_null=true;break}
                    let Ok(value)=d.win_stack.read(at) else{break};
                    operands.push(value);
                    parameters.push(InstanceArgument::Scalar);
                }
            }
            if hidden_null
                && let Some((method, result)) =
                    self.resolver
                        .instance_method(target, owner, &parameters, false)?
            {
                self.body.code.extend([0x11, local]);
                self.body.depth = self.body.depth.max(1);
                for (i, arg) in operands.into_iter().enumerate() {
                    self.body.depth = self.body.depth.max(1 + (i as u16) + arg.depth);
                    self.body.code.extend(arg.il);
                }
                self.vector_call_frame(d)?;
                d.clobber_outgoing(parameters.len()+2);
                self.emit_method(&method);
                if let Some(owner) = result {
                    let local = self.spill_scalar()?;
                    d.tag_pointer(0, Pointer::Object {local, owner: Some(owner)})?;
                }
                return self.instruction_span(start, d.pc);
            }
        }
        if self.consume_barrier(d, target)? {
            ensure!(
                d.stack_bytes % 16 == 8 && d.stack_bytes - d.saved.last().map_or(0, |s| s.0) >= 32,
                "invalid write barrier frame"
            );
            for reg in crate::class_init::VOLATILE {
                d.regs[reg] = None;
                d.pointers[reg] = None;
                d.low[reg] = None;
            }
            d.clobber_outgoing(0);
            d.rip_argument = None;
            return self.instruction_span(start, d.pc);
        }
        d.barrier_store = None;
        let owner = allocated.as_ref().map(|(_, ty)| *ty);
        let linked = if let Some((method, _)) = allocated {
            CallTarget {
                method,
                signature: StaticSignature {
                    parameters: vec![],
                    result: Primitive::I32,
                },
            }
        } else {
            self.resolver
                .call(target, d.rip_argument)
                .with_context(|| format!("direct native call to guest VA {target:#x}"))?
        };
        let args = if let Some(frame) = &d.i386 {
            frame.arguments(&linked.signature)?
        } else {
            ensure!(
                d.stack_bytes - d.saved.last().map_or(0, |(depth, _, _)| *depth) >= 32
                    && d.stack_bytes % 16 == 8,
                "invalid Windows x64 shadow space at call"
            );
            linked
                .signature
                .parameters
                .iter()
                .enumerate()
                .map(|(index, ty)| {
                    if let Some(&reg) = [1, 2, 8, 9].get(index) {
                        if *ty == Primitive::Bool {
                            d.low_byte(reg)
                        } else {
                            d.read(reg)
                        }
                    } else {
                        ensure!(
                            d.stack_bytes - d.saved.last().map_or(0, |s| s.0)
                                >= index as u32 * 8 + 8,
                            "no AMD64 outgoing argument slot"
                        );
                        let at=8*index as i64-i64::from(d.stack_bytes);
                        if *ty==Primitive::Bool {d.win_stack.read_byte(at)} else {d.win_stack.read(at)}
                    }
                })
                .collect::<Result<Vec<_>>>()?
        };
        self.instruction_span(start, d.pc)?;
        for (index, arg) in args.into_iter().enumerate() {
            self.body.depth = self.body.depth.max(index as u16 + arg.depth);
            self.body.code.extend(arg.il);
        }
        self.body.code.push(0x28);
        self.body.code.extend(linked.method.token.to_le_bytes());
        // Guest callee-saved registers and stack survive the call. Volatile
        // values have no defined value besides the ABI return register.
        d.rip_argument = None;
        for reg in [0, 1, 2, 8, 9, 10, 11] {
            d.regs[reg] = None;
            d.low[reg] = None;
            d.pointers[reg] = None;
        }
        if let Some(frame) = &mut d.i386 {
            frame.clobber_outgoing(linked.signature.parameters.len());
        } else {
            d.clobber_outgoing(linked.signature.parameters.len());
        }

        if linked.signature.result != Primitive::Void {
            let local = self.body.locals;
            self.body.locals = local
                .checked_add(1)
                .context("native call temporary budget")?;
            self.body.depth = self.body.depth.max(1);
            self.body.code.extend([0x13, local]); // stloc.s
            let value = Expression {
                il: vec![0x11, local],
                depth: 1,
            }; // ldloc.s
            if let Some(owner) = owner {
                d.tag_pointer(
                    0,
                    match owner {
                        AllocationType::Definition(def) => class_access::Pointer::Object {
                            local,
                            owner: Some(def),
                        },
                        AllocationType::Constructed(slot) => {
                            class_access::Pointer::GenericObject { local, slot }
                        }
                    },
                )?;
            } else if linked.signature.result == Primitive::Bool {
                d.low[0] = Some(value);
            } else {
                d.write(0, value)?;
            }
        }
        Ok(())
    }

    fn conditional_paths(
        &mut self,
        mut d: Decoder<'_>,
        result: Primitive,
        branches: u8,
        equality_only: bool,
    ) -> Result<()> {
        // Register MOVZX does not modify flags. MSVC places it between a
        // metadata guard comparison and Jcc to save an argument across a call.
        loop {
            let start = d.pc;
            let bytes = d.input.get(start..).context("missing flags consumer")?;
            if d.i386.is_none() && let Some(&first)=bytes.first() {
                d.pc+=1;
                if d.stack_move(first)? {self.instruction_span(start,d.pc)?;continue}
                d.pc=start;
            }
            let prefix = usize::from(
                d.i386.is_none() && matches!(bytes.first(), Some(0x40 | 0x41 | 0x44 | 0x45)),
            );
            if bytes.get(prefix..prefix + 2) == Some(&[0x0f, 0xb6])
                && bytes.get(prefix + 2).is_some_and(|m| m >> 6 == 3)
            {
                d.instruction(result)?;
            } else if d.i386.is_none()
                && {
                    let rex=usize::from(matches!(bytes.first(),Some(0x40..=0x4f)));
                    matches!(bytes.get(rex), Some(0x89 | 0x8b))
                        && bytes.get(rex+1).is_some_and(|m|m>>6==3)
                }
            {
                if !self.class_access(&mut d)? {
                    d.instruction(result)?;
                }
            } else {
                break;
            }
            self.instruction_span(start, d.pc)?;
        }
        let start = d.pc;
        let (condition, offset) = match d.byte()? {
            op @ 0x70..=0x7f => (op & 15, i32::from(d.byte()? as i8)),
            0x0f => {
                let op = d.byte()?;
                ensure!(
                    (0x80..=0x8f).contains(&op),
                    "unsupported near conditional branch"
                );
                (op & 15, d.imm32()?)
            }
            _ => bail!(
                "unsupported flags consumer at native RVA {:#x}",
                u64::from(self.rva) + start as u64
            ),
        };
        // TEST and byte guards only promise ZF here. CMP of two dwords
        // supports the CLR's signed and unsigned integer relations directly.
        ensure!(
            !equality_only || matches!(condition, 4 | 5),
            "unsupported flags after byte comparison or TEST"
        );
        let cil = match condition {
            2 => 0x44,
            3 => 0x41,
            4 => 0x3b,
            5 => 0x40,
            6 => 0x43,
            7 => 0x42,
            12 => 0x3f,
            13 => 0x3c,
            14 => 0x3e,
            15 => 0x3d,
            _ => bail!("unsupported integer comparison condition {condition}"),
        };
        self.instruction_span(start, d.pc)?;
        let target = usize::try_from(offset)
            .ok()
            .and_then(|n| d.pc.checked_add(n))
            .filter(|&t| t < d.input.len())
            .context("backward native branch or branch outside method window")?;
        self.body.code.push(cil);
        let patch = self.body.code.len();
        self.body.code.extend([0; 4]);
        self.path(d.clone(), result, branches + 1)?;
        let relative = i32::try_from(self.body.code.len() - (patch + 4))?;
        self.body.code[patch..patch + 4].copy_from_slice(&relative.to_le_bytes());
        if d.i386.is_none() && let Some(check)=self.resolver.cold_exception(self.rva.checked_add(target as u32).context("exception block RVA")?)? {
            self.body.code.push(0x16);
            self.emit_method(&check);
            self.body.depth=self.body.depth.max(1);
            // The callback always raises on zero. Keep the exit well-typed.
            if result!=Primitive::Void {self.body.code.push(0x16);}
            self.body.code.push(0x2a);
            return Ok(())
        }
        d.pc = target;
        self.path(d, result, branches + 1)
    }

    fn path(&mut self, mut d: Decoder<'_>, result: Primitive, branches: u8) -> Result<()> {
        ensure!(branches <= 32, "native branch nesting budget");
        loop {
            self.work += 1;
            ensure!(
                self.work <= 1024 && self.body.code.len() < 60 * 1024,
                "native lowering budget"
            );
            let start = d.pc;
            let location = u64::from(self.rva) + start as u64;
            let bytes = d
                .input
                .get(start..)
                .context("invalid native instruction offset")?;
            if d.i386.is_none() && d.frame_value()? {
                self.instruction_span(start,d.pc)?;
                continue;
            }
            if d.i386.is_none() && self.assignable_cast(&mut d)? {
                self.instruction_span(start,d.pc)?;
                continue;
            }
            // v27 AMD64 VirtualInvokeData is a (method pointer, MethodInfo*)
            // pair in the receiver class. Consume all three instructions together.
            if d.i386.is_none() && bytes.starts_with(&[0x48,0x8b,0x01,0x48,0x8b,0x90])
                && bytes.get(10..12) == Some(&[0xff,0x90])
                && let Some(class_access::Pointer::Object {local, owner:Some(owner)})=d.pointers[1]
            {
                let info = u32::from_le_bytes(bytes[6..10].try_into()?);
                let code = u32::from_le_bytes(bytes.get(12..16).context("truncated virtual call")?.try_into()?);
                ensure!(code >= 0x138 && (code - 0x138) % 16 == 0 && code.checked_add(8)==Some(info), "invalid virtual invoke pair");
                let (handle, returned) = self.resolver.virtual_getter(owner, ((code-0x138)/16) as usize)?;
                self.body.code.extend([0x11,local]);
                self.body.depth = self.body.depth.max(1);
                self.vector_call_frame(&mut d)?;
                d.xmm_low.fill(None);
                self.emit_method(&handle);
                let local = self.spill_scalar()?;
                d.tag_pointer(0,class_access::Pointer::Object{local,owner:Some(returned)})?;
                d.pc+=16;
                self.instruction_span(start,d.pc)?;
                continue;
            }
            if d.i386.is_none()
                && self
                    .vector_access(&mut d)
                    .with_context(|| format!("array operation at RVA {location:#x}"))?
            {
                self.instruction_span(start, d.pc)?;
                continue;
            }
            if d.i386.is_none()
                && self
                    .class_access(&mut d)
                    .with_context(|| format!("native image RVA {location:#x}, method+{start:#x}"))?
            {
                self.instruction_span(start, d.pc)?;
                if (bytes.first() == Some(&0x80) && !bytes.starts_with(&[0x80, 0x7c, 0x24]))
                    || (matches!(bytes.first(), Some(0x40..=0x4f)) && matches!(bytes.get(1),Some(0x80 | 0x39)))
                {
                    return self.conditional_paths(d, result, branches, true);
                }
                continue;
            }
            if d.i386.is_none() && bytes.first() == Some(&0xe9) {
                d.pc += 1;
                let disp = d.imm32()?;
                let target = (d.native_entry + d.pc as u64)
                    .checked_add_signed(i64::from(disp))
                    .context("invalid native tail target")?;
                if let Some(class_access::Pointer::TypeDescriptor(slot))=d.pointers[1]
                    && self.reference_result.is_some() && d.stack_bytes==0 && d.saved.is_empty() && d.frame_saves.is_empty()
                    && let Some((method,owner))=self.resolver.descriptor_result(target,slot,true)?
                {
                    ensure!(self.reference_result==Some(owner),"invalid type conversion result");
                    self.emit_method(&method);
                    self.body.depth=self.body.depth.max(1);
                    self.body.code.push(0x2a);
                    self.instruction_span(start,d.pc)?;
                    return Ok(())
                }
                ensure!(
                    result == Primitive::Void
                        && d.stack_bytes == 0
                        && d.saved.is_empty()
                        && d.frame_saves.is_empty(),
                    "invalid native tail call frame at {location:#x}"
                );
                if let Some(class_access::Pointer::MethodInfo(slot)) = d.pointers[1]
                    && let Some(clear) = self.resolver.closed_static_clear(target, slot)?
                {
                    self.emit_method(&clear);
                } else {
                    if !self.consume_barrier(&mut d,target)? {
                        ensure!(d.pointers[1]==Some(class_access::Pointer::Null),"unsupported native tail call at {location:#x}");
                        let callee=self.resolver.call(target,None)?;
                        ensure!(callee.signature.parameters.is_empty() && callee.signature.result==Primitive::Void,"incompatible tail signature");
                        self.emit_method(&callee.method);
                    }
                }
                self.instruction_span(start, d.pc)?;
                self.body.code.push(0x2a);
                return Ok(());
            }
            if bytes.first() == Some(&0xe8) {
                if let Err(error)=self.direct_call(&mut d) {
                    // Preserve side effects up to the exact instruction. An unbound
                    // native dependency in a conditional arm faults if that arm runs.
                    let target = d.native_entry.checked_add(start as u64+5)
                        .and_then(|pc|pc.checked_add_signed(i64::from(i32::from_le_bytes(bytes.get(1..5)?.try_into().ok()?))));
                    if branches>0 && let Some(crate::code::UnregisteredCallee(va))=error.downcast_ref()
                        && Some(*va)==target
                        && let Some(fault)=self.resolver.unbound_branch_call(location.try_into()?,*va)?
                    {
                        self.emit_method(&fault);
                        if result!=Primitive::Void {self.body.code.push(0x16); self.body.depth=self.body.depth.max(1);}
                        self.body.code.push(0x2a);
                        self.instruction_span(start,start+5)?;
                        return Ok(())
                    }
                    return Err(error).with_context(||format!("native image RVA {location:#x}, method+{start:#x}"));
                }
                continue;
            }
            if bytes.starts_with(&[0xc6, 0x05]) {
                // mov byte ptr [rip+disp32], imm8
                d.pc += 2;
                let disp = d.imm32()?;
                let value = d.byte()?;
                self.instruction_span(start, d.pc)?;
                self.body
                    .code
                    .extend(Expression::constant(i32::from(value)).il);
                self.body.depth = self.body.depth.max(1);
                self.field(&d, disp, true)?;
                continue;
            }
            if bytes.starts_with(&[0x80, 0x3d]) {
                // cmp byte ptr [rip+disp32], imm8
                d.pc += 2;
                let disp = d.imm32()?;
                let value = d.byte()?;
                self.instruction_span(start, d.pc)?;
                self.field(&d, disp, false)?;
                self.body
                    .code
                    .extend(Expression::constant(i32::from(value)).il);
                self.body.depth = self.body.depth.max(2);
                return self.conditional_paths(d, result, branches, true);
            }
            if d.i386.is_none()
                && matches!(bytes.first(), Some(0x48 | 0x49 | 0x4c | 0x4d))
                && bytes.get(1) == Some(&0x85)
                && bytes.get(2).is_some_and(|m| m >> 6 == 3)
            {
                let m = bytes[2];
                let r = usize::from(m >> 3 & 7) + usize::from(bytes[0] & 4) * 2;
                let b = usize::from(m & 7) + usize::from(bytes[0] & 1) * 8;
                let null_branch = match bytes.get(3..) {
                    Some([0x74, disp, ..]) => Some((5usize,i32::from(*disp as i8))),
                    Some([0x0f,0x84, a,b,c,e,..]) => Some((9usize,i32::from_le_bytes([*a,*b,*c,*e]))),
                    _=>None,
                };
                if let Some(class_access::ReferenceValue::Local(local)) =
                    d.pointers[r].and_then(class_access::Pointer::reference)
                    && r == b
                    && let Some((length,disp))=null_branch
                    && let Some(target) = u32::try_from(location)?.checked_add(length as u32).and_then(|pc|pc.checked_add_signed(disp))
                    && let Some(check) = self.resolver.null_throw_block(target)?
                {
                    self.body.code.extend([0x11, local]);
                    self.emit_method(&check);
                    self.body.depth = self.body.depth.max(1);
                    d.pc += length;
                    self.instruction_span(start, d.pc)?;
                    continue;
                }
                if let Some(
                    class_access::Pointer::Object { local, .. }
                    | class_access::Pointer::Vector { local, .. },
                ) = d.pointers[r]
                {
                    ensure!(r == b, "unsupported bit test of two object addresses");
                    self.body.code.extend([0x11, local, 0x16]);
                    self.body.depth = self.body.depth.max(2);
                    d.pc += 3;
                    self.instruction_span(start, d.pc)?;
                    return self.conditional_paths(d, result, branches, true);
                }
            }
            if bytes.first() == Some(&0x84)
                && bytes
                    .get(1)
                    .is_some_and(|m| m >> 6 == 3 && (m >> 3 & 7) < 4 && (m & 7) < 4)
            {
                d.pc += 1;
                let m = d.byte()?;
                let a = d.low_byte(usize::from(m & 7))?;
                let b = d.low_byte(usize::from(m >> 3 & 7))?;
                let tested = a.binary(b, 0x5f)?;
                self.body.depth = self.body.depth.max(tested.depth.max(2));
                self.body.code.extend(tested.il);
                self.body.code.push(0x16); // ldc.i4.0
                self.instruction_span(start, d.pc)?;
                return self.conditional_paths(d, result, branches, true);
            }
            if matches!(bytes.first(), Some(0x39 | 0x3b | 0x85))
                && bytes.get(1).is_some_and(|m| m >> 6 == 3)
            {
                let op = d.byte()?;
                let m = d.byte()?;
                let reg = usize::from(m >> 3 & 7);
                let rm = usize::from(m & 7);
                let (lhs, rhs) = if op == 0x3b { (reg, rm) } else { (rm, reg) };
                let (mut a, mut b) = (d.read(lhs)?, d.read(rhs)?);
                if op == 0x85 {
                    a = a.binary(b, 0x5f)?;
                    b = Expression::constant(0);
                }
                self.body.depth = self.body.depth.max(a.depth.max(1 + b.depth));
                self.body.code.extend(a.il);
                self.body.code.extend(b.il);
                self.instruction_span(start, d.pc)?;
                return self.conditional_paths(d, result, branches, op == 0x85);
            }
            if let Some(expected) = self.reference_result
                && matches!(bytes.first(), Some(0xc2 | 0xc3))
            {
                let expr = match d.pointers[0] {
                    Some(class_access::Pointer::Object {local, owner:Some(owner)}) if owner == expected =>
                        Expression { il: vec![0x11, local], depth:1 },
                    Some(class_access::Pointer::Null) => Expression::constant(0),
                    _ => bail!("unexpected managed reference return type at RVA {location:#x}"),
                };
                d.regs[0] = Some(expr);
            }
            let value = d
                .instruction(result)
                .with_context(|| format!("native image RVA {location:#x}, method+{start:#x}"))?;
            self.instruction_span(start, d.pc)?;
            if let Some(value) = value {
                self.body.depth = self.body.depth.max(value.depth);
                self.body.code.extend(value.code);
                return Ok(());
            }
        }
    }
}

pub fn lift(code: &[u8], image_base: u64, rva: u32, sig: &StaticSignature) -> Result<Lifted> {
    lift_for(Architecture::Amd64, code, image_base, rva, sig)
}

pub fn lift_for(
    arch: Architecture,
    code: &[u8],
    image_base: u64,
    rva: u32,
    sig: &StaticSignature,
) -> Result<Lifted> {
    lift_linked(arch, code, image_base, rva, sig, &mut |_, _| {
        bail!("no native call resolver attached")
    })
}

pub(super) fn lift_linked(
    arch: Architecture,
    code: &[u8],
    image_base: u64,
    rva: u32,
    sig: &StaticSignature,
    link: &mut dyn FnMut(u64, Option<u64>) -> Result<CallTarget>,
) -> Result<Lifted> {
    lift_with_classes(arch, code, image_base, rva, sig, &mut CallsOnly(link))
}

pub(super) fn lift_with_classes(
    arch: Architecture,
    code: &[u8],
    image_base: u64,
    rva: u32,
    sig: &StaticSignature,
    resolver: &mut dyn Resolver,
) -> Result<Lifted> {
    lift_typed(arch, code, image_base, rva, sig, resolver, &[], None)
}

pub(super) fn lift_typed(
    arch: Architecture,
    code: &[u8],
    image_base: u64,
    rva: u32,
    sig: &StaticSignature,
    resolver: &mut dyn Resolver,
    reference_arguments: &[InstanceArgument],
    reference_result: Option<u32>,
) -> Result<Lifted> {
    ensure!(
        sig.parameters.len() <= Architecture::MAX_SCALAR_ARGS,
        "IL2CPP scalar argument budget exceeded"
    );
    let mut d = Decoder {
        input: code,
        i386: if arch == Architecture::X86 {
            Some(i386::Frame::new(sig)?)
        } else {
            None
        },
        pc: 0,
        regs: Default::default(),
        stack_bytes: 0,
        win_stack: amd64::Stack::new(arch, sig)?,
        saved: Vec::new(),
        native_entry: image_base
            .checked_add(u64::from(rva))
            .context("native entry VA overflow")?,
        low: Default::default(),
        rip_argument: None,
        pointers: [None; 16],
        frame_saves: vec![],
        xmm_low: [None; 6],
        xmm_block:Default::default(),
        barrier_store: None,
    };
    if arch == Architecture::Amd64 {
        for (n, (&p, reg)) in sig.parameters.iter().zip([1, 2, 8, 9]).enumerate() {
            match p {
                Primitive::I32 | Primitive::U32 => {
                    d.regs[reg] = Some(Expression {
                        il: vec![0x02 + n as u8],
                        depth: 1,
                    })
                }
                // AMD64 does not guarantee zeroed upper register bits for narrow
                // arguments. Never translate a full-width read of such a register.
                Primitive::Bool => d.low[reg] = Some(Expression::argument(n)),
                Primitive::Void => bail!("void IL2CPP parameter"),
            }
        }
    }
    ensure!(
        code.len() <= 4096,
        "native scalar body exceeds decode window"
    );
    let mut output = Emitter {
        reference_result,
        resolver,
        body: Lifted {
            locals: 0,
            code: Vec::new(),
            depth: 0,
            image_operands: Vec::new(),
        },
        owners: vec![None; code.len()],
        work: 0,
        rva,
    };
    if !reference_arguments.is_empty() {
        ensure!(
            arch == Architecture::Amd64
                && reference_arguments.len() == sig.parameters.len()
                && reference_arguments.iter().skip(4).all(|arg|matches!(arg,InstanceArgument::Scalar)),
            "unsupported reference call signature"
        );
        for (n, (&owner, reg)) in reference_arguments.iter().zip([1, 2, 8, 9]).enumerate() {
            let local=output.body.locals;
            let pointer=match owner{
                InstanceArgument::Descriptor(slot)=>{d.tag_pointer(reg,class_access::Pointer::TypeDescriptor(slot))?;continue},
                InstanceArgument::Scalar=>continue,
                InstanceArgument::Class(owner)=>class_access::Pointer::Object{local,owner:Some(owner)},
                InstanceArgument::Vector(element)=>class_access::Pointer::Vector{local,element},
                InstanceArgument::Factory(method)=>class_access::Pointer::FactoryResult{local,method},
            };
            output.body.code.extend([0x02+n as u8,0x13,local]);
            output.body.locals+=1;
            output.body.depth=output.body.depth.max(1);
            d.tag_pointer(reg,pointer)?;
        }
        if let Some(&hidden)=[1,2,8,9].get(reference_arguments.len()) {
            d.tag_pointer(hidden,class_access::Pointer::Null)?;
        }
    }
    output.path(d, sig.result, 0)?;
    Ok(output.body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clr::{Runtime, Value};

    fn call(bytes: &[u8], args: &[i32], result: Primitive) -> Result<Option<Value>> {
        let sig = StaticSignature {
            result,
            parameters: vec![Primitive::I32; args.len()],
        };
        let body = lift(bytes, 0x180000000, 0x1000, &sig)?;
        let mut vm = Runtime::new();
        let handle =
            vm.define_scalar_il(args.len(), result != Primitive::Void, body.depth, body.code)?;
        Ok(vm.invoke(
            handle,
            &args.iter().copied().map(Value::I32).collect::<Vec<_>>(),
        )?)
    }

    #[test]
    fn address_arithmetic_on_zero_and_scalar_registers_wraps_without_a_memory_read() -> Result<()> {
        // RoomGirl zeroes r9d and obtains the RegexOptions argument in r8d.
        let original = [
            0x45, 0x33, 0xc9, 0x45, 0x8d, 0x41, 8, 0x41, 0x8b, 0xc0, 0xc3,
        ];
        assert_eq!(call(&original, &[], Primitive::I32)?, Some(Value::I32(8)));
        assert_eq!(
            call(&[0x8d, 0x41, 0xff, 0xc3], &[i32::MIN], Primitive::I32)?,
            Some(Value::I32(i32::MAX))
        );
        Ok(())
    }

    #[test]
    fn extended_registers_partial_writes_and_signed_immediates() -> Result<()> {
        // mov eax,r9d ; imul eax,eax,-2 ; xor eax,r8d ; ret
        assert_eq!(
            call(
                &[0x41, 0x8b, 0xc1, 0x6b, 0xc0, 0xfe, 0x41, 0x33, 0xc0, 0xc3],
                &[0, 0, 5, 7],
                Primitive::I32
            )?,
            Some(Value::I32(-14 ^ 5))
        );
        // mov eax,ecx ; mov al,1 ; ret
        let bytes = [0x8b, 0xc1, 0xb0, 1, 0xc3];
        assert_eq!(
            call(&bytes, &[0x1234], Primitive::I32)?,
            Some(Value::I32(0x1201))
        );
        assert_eq!(
            call(&bytes, &[0x1234], Primitive::Bool)?,
            Some(Value::I32(1))
        );
        assert!(call(&[0xb0, 1, 0xc3], &[], Primitive::I32).is_err());
        Ok(())
    }

    #[test]
    fn near_return_with_zero_cleanup_preserves_the_return_value() -> Result<()> {
        assert_eq!(
            call(&[0x8b, 0xc1, 0xc2, 0, 0], &[19], Primitive::I32)?,
            Some(Value::I32(19))
        );
        assert_eq!(call(&[0xc2, 0, 0], &[], Primitive::Void)?, None);
        assert!(call(&[0xc2, 4, 0], &[], Primitive::Void).is_err());
        assert!(call(&[0xc2, 0], &[], Primitive::Void).is_err());
        Ok(())
    }

    #[test]
    fn narrow_register_arguments_only_define_the_low_byte() -> Result<()> {
        let sig = StaticSignature {
            result: Primitive::I32,
            parameters: vec![Primitive::Bool],
        };
        // test cl,cl; jz zero; movzx eax,cl; ret; zero: xor eax,eax; ret
        let code = [
            0x84, 0xc9, 0x74, 4, 0x0f, 0xb6, 0xc1, 0xc3, 0x31, 0xc0, 0xc3,
        ];
        let mut vm = ImageRuntime::new(Default::default());
        let lifted = lift(&code, 0x180000000, 0x1500, &sig)?;
        let method = vm.install(&sig, lifted, |_, _| bail!("unexpected image access"))?;
        for v in [0, 1] {
            assert_eq!(
                vm.invoke(method.clone(), &[Value::I32(v)])?,
                Some(Value::I32(v))
            );
        }
        assert!(lift(&[0x8b, 0xc1, 0xc3], 0x180000000, 0x1500, &sig).is_err());
        Ok(())
    }

    #[test]
    fn signed_and_unsigned_branches_preserve_saved_registers() -> Result<()> {
        // push rbx; mov ebx,ecx; cmp ebx,edx; jcc take; mov eax,edx;
        // pop rbx; ret; take: mov eax,ebx; pop rbx; ret
        let mut bytes = [
            0x53, 0x8b, 0xd9, 0x3b, 0xda, 0x7c, 4, 0x8b, 0xc2, 0x5b, 0xc3, 0x8b, 0xc3, 0x5b, 0xc3,
        ];
        for (a, b) in [(-3_i32, 1_i32), (2, 1), (i32::MIN, i32::MAX), (7, 7)] {
            bytes[5] = 0x7c; // JL
            assert_eq!(
                call(&bytes, &[a, b], Primitive::I32)?,
                Some(Value::I32(a.min(b)))
            );
            bytes[5] = 0x72; // JB
            assert_eq!(
                call(&bytes, &[a, b], Primitive::I32)?,
                Some(Value::I32((a as u32).min(b as u32) as i32))
            );
        }
        bytes[13] = 0x5e; // pop rsi after saving rbx
        assert!(call(&bytes, &[1, 2], Primitive::I32).is_err());
        Ok(())
    }

    #[test]
    fn lea_uses_the_preferred_guest_base_and_next_instruction() -> Result<()> {
        // lea r8,[rip-16]; mov eax,r8d; ret
        assert_eq!(
            call(
                &[
                    0x4c, 0x8d, 0x05, 0xf0, 0xff, 0xff, 0xff, 0x41, 0x8b, 0xc0, 0xc3
                ],
                &[],
                Primitive::I32
            )?,
            Some(Value::I32(0x80000ff7u32 as i32))
        );
        Ok(())
    }

    #[test]
    fn mutable_image_guard_is_evaluated_on_every_call_and_is_private_to_the_image() -> Result<()> {
        // cmp byte ptr [rip+disp], 0; jne already; mov byte ptr [rip+disp], 1;
        // mov eax, 41; ret; already: mov eax, 99; ret
        fn body(base: u32, field: u32) -> Vec<u8> {
            let mut bytes = vec![0x80, 0x3d];
            bytes.extend((i64::from(field) - i64::from(base + 7)).to_le_bytes()[..4].iter());
            bytes.extend([0, 0x75, 13, 0xc6, 5]);
            bytes.extend((i64::from(field) - i64::from(base + 16)).to_le_bytes()[..4].iter());
            bytes.extend([1, 0xb8, 41, 0, 0, 0, 0xc3, 0xb8, 99, 0, 0, 0, 0xc3]);
            bytes
        }
        let signature = StaticSignature {
            parameters: vec![],
            result: Primitive::I32,
        };
        for (base, field) in [(0x1000, 0x9000), (0x32000, 0x28000)] {
            let mut runtime = ImageRuntime::new(Default::default());
            let register = |vm: &mut ImageRuntime, entry| {
                let body = lift(&body(entry, field), 0x180000000, entry, &signature)?;
                vm.install(&signature, body, |rva, _| {
                    ensure!(rva == field, "wrong image address");
                    Ok(0)
                })
            };
            let one = register(&mut runtime, base)?;
            let two = register(&mut runtime, base + 64)?;
            assert_eq!(runtime.invoke(one, &[])?, Some(Value::I32(41)));
            assert_eq!(runtime.invoke(two, &[])?, Some(Value::I32(99)));
        }
        Ok(())
    }

    #[test]
    fn win64_relative_call_uses_the_linked_method_once_and_returns_through_cil() -> Result<()> {
        let signature = StaticSignature {
            parameters: vec![Primitive::I32, Primitive::I32],
            result: Primitive::I32,
        };
        let base = 0x180000000;
        let mut runtime = ImageRuntime::new(Default::default());
        let leaf = lift(&[0x8b, 0xc1, 0x2b, 0xc2, 0xc3], base, 0x1100, &signature)?;
        let handle = runtime.install(&signature, leaf, |_, _| bail!("unexpected image access"))?;
        // Allocate shadow space; call subtract; restore stack; add 7; return.
        let code = [
            0x48, 0x83, 0xec, 0x28, 0xe8, 0xf7, 0, 0, 0, 0x48, 0x83, 0xc4, 0x28, 0x83, 0xc0, 7,
            0xc3,
        ];
        let wrapper = lift_linked(
            Architecture::Amd64,
            &code,
            base,
            0x1000,
            &signature,
            &mut |target, _| {
                ensure!(target == base + 0x1100, "incorrect direct call destination");
                Ok(CallTarget {
                    method: handle.clone(),
                    signature: signature.clone(),
                })
            },
        )?;
        let wrapper =
            runtime.install(&signature, wrapper, |_, _| bail!("unexpected image access"))?;
        assert_eq!(
            runtime.invoke(wrapper, &[Value::I32(13), Value::I32(8)])?,
            Some(Value::I32(12))
        );
        Ok(())
    }

    #[test]
    fn stack_passed_fifth_argument_crosses_a_native_call_on_both_abis() -> Result<()> {
        let callee = StaticSignature {
            result: Primitive::I32,
            parameters: vec![Primitive::I32; 5],
        };
        let caller = StaticSignature {
            result: Primitive::I32,
            parameters: vec![Primitive::I32],
        };
        for (arch, leaf, wrapper) in [
            // Stack dword #5 at ESP + 20. Push arg5,4,3,2,1; call leaf.
            (
                Architecture::X86,
                &[0x8b, 0x44, 0x24, 20, 0xc3][..],
                &[
                    0xff, 0x74, 0x24, 4, 0x6a, 4, 0x6a, 3, 0x6a, 2, 0x6a, 1, 0xe8, 0xef, 0, 0, 0,
                    0x83, 0xc4, 20, 0xc3,
                ][..],
            ),
            // Stack dword #5 at RSP + 40 on entry and RSP + 32 before CALL.
            (
                Architecture::Amd64,
                &[0x8b, 0x44, 0x24, 40, 0xc3][..],
                &[
                    0x48, 0x83, 0xec, 40, 0x89, 0x4c, 0x24, 32, 0xba, 2, 0, 0, 0, 0x41, 0xb8, 3, 0,
                    0, 0, 0x41, 0xb9, 4, 0, 0, 0, 0xe8, 0xe2, 0, 0, 0, 0x48, 0x83, 0xc4, 40, 0xc3,
                ][..],
            ),
        ] {
            let mut runtime = ImageRuntime::new(Default::default());
            let leaf = lift_for(arch, leaf, 0x400000, 0x1100, &callee)?;
            let method = runtime.install(&callee, leaf, |_, _| bail!("unexpected image access"))?;
            let wrapper = lift_linked(arch, wrapper, 0x400000, 0x1000, &caller, &mut |va, _| {
                ensure!(va == 0x401100, "wrong call destination {va:#x}");
                Ok(CallTarget {
                    method: method.clone(),
                    signature: callee.clone(),
                })
            })?;
            let method =
                runtime.install(&caller, wrapper, |_, _| bail!("unexpected image access"))?;
            for val in [i32::MIN, 0, 99] {
                assert_eq!(
                    runtime.invoke(method.clone(), &[Value::I32(val)])?,
                    Some(Value::I32(val))
                );
            }
        }
        Ok(())
    }

    #[test]
    fn i386_frame_pointer_locals_and_saved_registers_round_trip() -> Result<()> {
        let signature = StaticSignature {
            parameters: vec![Primitive::I32; 2],
            result: Primitive::I32,
        };
        // Frame pointer, one spill, saved EBX. INC EBX is opcode 43 on i386.
        let code = [
            0x55, 0x8b, 0xec, 0x83, 0xec, 4, 0x53, 0x8b, 0x5d, 8, 0x43, 0x89, 0x5d, 0xfc, 0x8b,
            0x45, 0xfc, 0x2b, 0x45, 12, 0x5b, 0xc9, 0xc3,
        ];
        let mut runtime = ImageRuntime::new(Default::default());
        let body = lift_for(Architecture::X86, &code, 0x400000, 0x2400, &signature)?;
        let f = runtime.install(&signature, body, |_, _| bail!("unexpected image access"))?;
        assert_eq!(
            runtime.invoke(f, &[Value::I32(5), Value::I32(9)])?,
            Some(Value::I32(-3))
        );
        for invalid in [
            &[0x8b, 0x44, 0x24, 12, 0xc3][..],
            &[0x43, 0xc3],
            &[0x55, 0xc3],
            &[0x8b, 4, 0x24, 0xc3],
            &[0x8b, 0x45, 8, 0xc3],
        ] {
            assert!(lift_for(Architecture::X86, invalid, 0x400000, 0x2400, &signature).is_err());
        }
        Ok(())
    }

    #[test]
    fn never_executes_a_partially_understood_method() {
        for bytes in [
            &[0x8b, 0x01, 0xc3][..],               // memory
            &[0x33, 0xc0, 0xe8, 0, 0, 0, 0, 0xc3], // call after a known return value
            &[0x48, 0x83, 0xec, 0x28, 0xc3],       // stack not restored
            &[0x8b, 0xc2, 0xc3],                   // undeclared RDX (potential hidden MethodInfo*)
            &[0x89, 0xcb, 0xc3],                   // clobber RBX
            &[0x31, 0xc0, 0x74, 1, 0xc3, 0xc3],    // conditional branch
            &[0xb8, 1, 2, 3],                      // truncated immediate
        ] {
            assert!(call(bytes, &[3], Primitive::I32).is_err(), "{bytes:x?}");
        }
    }
}
