//! Contract for a future native compiler.
//!
//! This module describes code and the metadata a managed runtime needs to
//! manage it. It does **not** allocate executable memory, install machine code,
//! or provide a working JIT. [`InterpreterOnly`] reports that limitation.
//!
//! Layouts below are an explicitly agreed native representation. They must not
//! be inferred from the Rust layout of `Value`, `HashMap`, or `ManagedByRef`.
//! Structural validation detects malformed compiler output, but cannot prove
//! native instruction correctness, complete GC liveness, or safe relocation.
use crate::metadata::{ExceptionKind, MethodBody, MethodSig};
use crate::value::{FieldHandle, MethodHandle, TypeHandle};
use crate::{Error, Result};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InstructionSet {
    X86_64,
    Aarch64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlatformAbi {
    SystemV,
    Windows,
    Aapcs64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Target {
    pub isa: InstructionSet,
    pub abi: PlatformAbi,
}
impl Target {
    pub fn pointer_size(self) -> u32 {
        8
    }
    pub fn validate(self) -> Result<()> {
        if matches!(
            (self.isa, self.abi),
            (
                InstructionSet::X86_64,
                PlatformAbi::SystemV | PlatformAbi::Windows
            ) | (
                InstructionSet::Aarch64,
                PlatformAbi::Aapcs64 | PlatformAbi::Windows
            )
        ) {
            Ok(())
        } else {
            Err(contract("ISA and platform ABI do not match"))
        }
    }
    fn valid_register(self, register: u16) -> bool {
        match self.isa {
            InstructionSet::X86_64 => register < 16,
            InstructionSet::Aarch64 => register < 31,
        }
    }
    fn instruction_alignment(self) -> u32 {
        match self.isa {
            InstructionSet::X86_64 => 1,
            InstructionSet::Aarch64 => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CallingConvention {
    /// The target's C ABI. The runtime supplies a bridge where necessary.
    TargetC,
    /// A versioned managed ABI; never the unstable Rust ABI.
    RuntimeManaged,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum AbiValue {
    Void,
    I32,
    I64,
    NativeInt,
    F32,
    F64,
    NativePointer,
    ObjectReference,
    ManagedByRef,
    ValueType(TypeHandle),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AbiSignature {
    pub convention: CallingConvention,
    pub parameters: Vec<AbiValue>,
    pub return_value: AbiValue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReferenceLayout {
    /// May describe an opaque handle rather than a machine address.
    pub object_size: u32,
    pub object_alignment: u32,
    /// Must preserve the owner of an interior reference across collections.
    pub byref_size: u32,
    pub byref_alignment: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagedAbi {
    pub version: u32,
    pub references: ReferenceLayout,
    /// Hidden arguments precede the managed arguments in the native entry ABI.
    /// Typical uses are the thread/runtime context and generic dictionaries.
    pub hidden_arguments: Vec<AbiValue>,
    /// Includes `this` when present, but excludes hidden arguments.
    pub signature: AbiSignature,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RootKind {
    Object,
    ByRef,
    PinnedObject,
}
impl RootKind {
    fn size(self, layout: ReferenceLayout) -> u32 {
        match self {
            Self::Object | Self::PinnedObject => layout.object_size,
            Self::ByRef => layout.byref_size,
        }
    }
    fn alignment(self, layout: ReferenceLayout) -> u32 {
        match self {
            Self::Object | Self::PinnedObject => layout.object_alignment,
            Self::ByRef => layout.byref_alignment,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GcField {
    pub offset: u32,
    pub kind: RootKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValueLayout {
    pub size: u32,
    pub alignment: u32,
    /// Includes references embedded inside unboxed value types.
    pub references: Vec<GcField>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldPlacement {
    pub field: FieldHandle,
    pub offset: u32,
    pub layout: ValueLayout,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeLayout {
    pub ty: TypeHandle,
    /// Offsets share the representation's agreed origin, not an assumed CLR header.
    pub layout: ValueLayout,
    pub fields: Vec<FieldPlacement>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvaluationRootMap {
    pub il_offset: u32,
    pub values: Vec<ValueLayout>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GcFrameLayout {
    pub arguments: Vec<ValueLayout>,
    pub locals: Vec<ValueLayout>,
    /// Typed evaluation-stack snapshots provided by the IL analysis pass.
    pub evaluation_points: Vec<EvaluationRootMap>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HelperId(pub u32);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostHelperAbi {
    pub id: HelperId,
    pub symbol: String,
    pub signature: AbiSignature,
    /// Such a call site needs a stack map containing every live managed root.
    pub may_collect: bool,
    /// The installer must provide the agreed exception propagation bridge.
    pub may_throw: bool,
}

#[derive(Clone, Debug)]
pub struct MethodCompilation {
    pub method: MethodHandle,
    pub signature: MethodSig,
    pub body: MethodBody,
    pub target: Target,
    pub managed_abi: ManagedAbi,
    pub type_layouts: Vec<TypeLayout>,
    pub gc_roots: GcFrameLayout,
    pub helpers: Vec<HostHelperAbi>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelocationKind {
    AbsolutePointer,
    Absolute32,
    PcRelative32,
    Aarch64Call26,
    Aarch64Page21,
    Aarch64PageOffset12,
}
impl RelocationKind {
    fn width(self, target: Target) -> Result<u32> {
        match self {
            Self::AbsolutePointer => Ok(target.pointer_size()),
            Self::Absolute32 => Ok(4),
            Self::PcRelative32 if target.isa == InstructionSet::X86_64 => Ok(4),
            Self::Aarch64Call26 | Self::Aarch64Page21 | Self::Aarch64PageOffset12
                if target.isa == InstructionSet::Aarch64 =>
            {
                Ok(4)
            }
            _ => Err(contract("relocation kind does not match ISA")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Symbol {
    Helper(HelperId),
    Method(MethodHandle),
    Type(TypeHandle),
    CodeOffset(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relocation {
    pub offset: u32,
    pub kind: RelocationKind,
    pub target: Symbol,
    pub addend: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RootLocation {
    /// Byte offset from the native frame base used by the unwinder.
    Stack(u32),
    /// Integer register numbering is target specific and recorded in `Target`.
    Register(u16),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StackRoot {
    pub location: RootLocation,
    pub kind: RootKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StackMap {
    /// Address of the safepoint instruction, relative to the code buffer.
    pub native_offset: u32,
    pub roots: Vec<StackRoot>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallSiteTarget {
    Helper(HelperId),
    Managed(MethodHandle),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallSite {
    pub native_offset: u32,
    pub target: CallSiteTarget,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeExceptionRegion {
    pub il_clause_index: u32,
    pub try_start: u32,
    pub try_end: u32,
    pub handler_start: u32,
    pub handler_end: u32,
    pub filter_entry: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnwindFormat {
    DwarfCfi,
    WindowsX64,
    WindowsArm64,
    /// A true leaf with no native stack frame and no calls.
    FramelessLeaf,
    /// A documented runtime-specific frame descriptor, interpreted by the host.
    RuntimeDescriptor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnwindInfo {
    pub code_start: u32,
    pub code_end: u32,
    pub format: UnwindFormat,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IlNativeMap {
    pub il_offset: u32,
    pub native_offset: u32,
}

#[derive(Clone, Debug)]
pub struct CompiledMethod {
    pub method: MethodHandle,
    pub target: Target,
    pub abi_version: u32,
    /// Ordinary bytes. Nothing in this crate treats this vector as executable.
    pub code: Vec<u8>,
    pub entry: u32,
    pub frame_size: u32,
    pub relocations: Vec<Relocation>,
    pub stack_maps: Vec<StackMap>,
    pub call_sites: Vec<CallSite>,
    pub exceptions: Vec<NativeExceptionRegion>,
    pub unwind: Vec<UnwindInfo>,
    pub il_map: Vec<IlNativeMap>,
}

/// A backend translates validated IL and an agreed runtime ABI into an inert
/// code image. Code publication/relocation/GC registration is a separate phase.
pub trait CompilerBackend: Send + Sync {
    fn name(&self) -> &str;
    fn supports(&self, target: Target) -> bool;
    fn compile(&self, method: &MethodCompilation) -> Result<CompiledMethod>;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct InterpreterOnly;
impl CompilerBackend for InterpreterOnly {
    fn name(&self) -> &str {
        "interpreter-only"
    }
    fn supports(&self, _target: Target) -> bool {
        false
    }
    fn compile(&self, _method: &MethodCompilation) -> Result<CompiledMethod> {
        Err(Error::Unsupported(
            "no native compiler is installed; managed execution remains interpreted".into(),
        ))
    }
}

/// Validate both sides of a backend invocation. Passing this structural check
/// does not authorize installation or prove the code is memory safe.
pub fn compile_checked(
    backend: &dyn CompilerBackend,
    request: &MethodCompilation,
) -> Result<CompiledMethod> {
    request.validate()?;
    if !backend.supports(request.target) {
        return Err(Error::Unsupported(format!(
            "compiler '{}' does not support {:?}",
            backend.name(),
            request.target
        )));
    }
    let compiled = backend.compile(request)?;
    compiled.validate_against(request)?;
    Ok(compiled)
}

fn contract(message: impl Into<String>) -> Error {
    Error::InvalidProgram(format!("JIT contract: {}", message.into()))
}
fn alignment(size: u32, alignment: u32) -> Result<()> {
    if alignment == 0 || !alignment.is_power_of_two() || (size != 0 && alignment > size) {
        return Err(contract("invalid native layout alignment"));
    }
    Ok(())
}
fn range(start: u32, size: u32, limit: usize) -> Result<()> {
    if u64::from(start) + u64::from(size) > limit as u64 {
        Err(contract("native layout/code range exceeds its container"))
    } else {
        Ok(())
    }
}
fn code_range(start: u32, end: u32, limit: usize) -> Result<()> {
    if start >= end {
        return Err(contract("empty or reversed native code range"));
    }
    range(start, end - start, limit)
}

impl ValueLayout {
    fn validate(&self, references: ReferenceLayout) -> Result<()> {
        alignment(self.size, self.alignment)?;
        let mut occupied = Vec::new();
        for root in &self.references {
            let size = root.kind.size(references);
            range(root.offset, size, self.size as usize)?;
            if root.offset % root.kind.alignment(references) != 0 {
                return Err(contract("unaligned GC field"));
            }
            occupied.push((root.offset, root.offset + size));
        }
        occupied.sort_unstable();
        if occupied.windows(2).any(|v| v[0].1 > v[1].0) {
            return Err(contract("overlapping GC fields"));
        }
        Ok(())
    }
}

fn validate_abi(signature: &AbiSignature, types: &HashSet<&TypeHandle>) -> Result<()> {
    for value in signature
        .parameters
        .iter()
        .chain(std::iter::once(&signature.return_value))
    {
        if let AbiValue::ValueType(ty) = value {
            if !types.contains(ty) {
                return Err(contract("ABI value type has no native layout"));
            }
        }
    }
    if signature.parameters.iter().any(|v| *v == AbiValue::Void) {
        return Err(contract("void ABI parameter"));
    }
    Ok(())
}

impl MethodCompilation {
    pub fn validate(&self) -> Result<()> {
        self.target.validate()?;
        if self.method.token >> 24 != 6 || self.method.token & 0xffffff == 0 {
            return Err(contract("compilation request needs a MethodDef identity"));
        }
        if self.body.code.is_empty() {
            return Err(contract("empty IL method"));
        }
        if self.managed_abi.version == 0 {
            return Err(contract("managed ABI version must be explicit"));
        }
        let refs = self.managed_abi.references;
        if refs.object_size == 0 || refs.byref_size == 0 {
            return Err(contract("zero-sized managed reference representation"));
        }
        alignment(refs.object_size, refs.object_alignment)?;
        alignment(refs.byref_size, refs.byref_alignment)?;
        let parameters = self.signature.params.len() + usize::from(self.signature.has_this);
        if self.managed_abi.signature.parameters.len() != parameters
            || self.gc_roots.arguments.len() != parameters
        {
            return Err(contract(
                "managed argument layout count does not match signature",
            ));
        }
        if self.signature.return_type.is_void()
            != (self.managed_abi.signature.return_value == AbiValue::Void)
        {
            return Err(contract(
                "managed return ABI disagrees with void/non-void signature",
            ));
        }
        if self.gc_roots.locals.len() != self.body.locals.len() {
            return Err(contract("local GC layout count does not match IL locals"));
        }
        if self
            .managed_abi
            .hidden_arguments
            .iter()
            .any(|v| *v == AbiValue::Void)
        {
            return Err(contract("void hidden ABI argument"));
        }
        let mut types = HashSet::default();
        for ty in &self.type_layouts {
            if !types.insert(&ty.ty) {
                return Err(contract("duplicate native type layout"));
            }
            ty.layout.validate(refs)?;
            let mut fields = HashSet::new();
            for field in &ty.fields {
                if !fields.insert(&field.field) {
                    return Err(contract("duplicate native field placement"));
                }
                field.layout.validate(refs)?;
                range(field.offset, field.layout.size, ty.layout.size as usize)?;
                if field.offset % field.layout.alignment != 0 {
                    return Err(contract("unaligned native field placement"));
                }
                for root in &field.layout.references {
                    let offset = field
                        .offset
                        .checked_add(root.offset)
                        .ok_or_else(|| contract("native field offset overflow"))?;
                    if !ty
                        .layout
                        .references
                        .iter()
                        .any(|r| r.offset == offset && r.kind == root.kind)
                    {
                        return Err(contract("embedded field root missing from type GC layout"));
                    }
                }
            }
        }
        validate_abi(&self.managed_abi.signature, &types)?;
        for hidden in &self.managed_abi.hidden_arguments {
            if let AbiValue::ValueType(ty) = hidden {
                if !types.contains(ty) {
                    return Err(contract("hidden ABI type has no layout"));
                }
            }
        }
        for layout in self.gc_roots.arguments.iter().chain(&self.gc_roots.locals) {
            layout.validate(refs)?;
        }
        let mut points = HashSet::new();
        for point in &self.gc_roots.evaluation_points {
            if point.il_offset as usize >= self.body.code.len() || !points.insert(point.il_offset) {
                return Err(contract("invalid or duplicate IL evaluation-root point"));
            }
            if point.values.len() > usize::from(self.body.max_stack) {
                return Err(contract("evaluation root map exceeds maxstack"));
            }
            for value in &point.values {
                value.validate(refs)?;
            }
        }
        let mut ids = HashSet::new();
        let mut symbols = HashSet::new();
        for helper in &self.helpers {
            if helper.symbol.is_empty()
                || helper.symbol.contains('\0')
                || !ids.insert(helper.id)
                || !symbols.insert(&helper.symbol)
            {
                return Err(contract("invalid or duplicate helper identity"));
            }
            validate_abi(&helper.signature, &types)?;
        }
        for clause in &self.body.exception_clauses {
            if clause.try_length == 0 || clause.handler_length == 0 {
                return Err(contract("empty IL exception region"));
            }
            range(clause.try_offset, clause.try_length, self.body.code.len())?;
            range(
                clause.handler_offset,
                clause.handler_length,
                self.body.code.len(),
            )?;
            if let ExceptionKind::Filter(offset) = clause.kind {
                if offset >= clause.handler_offset {
                    return Err(contract("invalid IL filter location"));
                }
            }
        }
        Ok(())
    }
}

impl CompiledMethod {
    pub fn validate_against(&self, request: &MethodCompilation) -> Result<()> {
        request.validate()?;
        if self.method != request.method
            || self.target != request.target
            || self.abi_version != request.managed_abi.version
        {
            return Err(contract(
                "compiled method identity, target, or ABI mismatch",
            ));
        }
        if self.code.is_empty() || self.code.len() > u32::MAX as usize {
            return Err(contract("invalid native code length"));
        }
        let instruction_alignment = self.target.instruction_alignment();
        if self.entry as usize >= self.code.len()
            || self.entry % instruction_alignment != 0
            || self.code.len() % instruction_alignment as usize != 0
        {
            return Err(contract("native entry/code is out of bounds or misaligned"));
        }
        let helpers: HashMap<_, _> = request.helpers.iter().map(|h| (h.id, h)).collect();
        let mut relocated = Vec::new();
        for relocation in &self.relocations {
            let width = relocation.kind.width(self.target)?;
            range(relocation.offset, width, self.code.len())?;
            if self.target.isa == InstructionSet::Aarch64 && relocation.offset % 4 != 0 {
                return Err(contract("unaligned AArch64 relocation"));
            }
            match &relocation.target {
                Symbol::Helper(id) if !helpers.contains_key(id) => {
                    return Err(contract("relocation references an undeclared host helper"))
                }
                Symbol::CodeOffset(offset) if *offset as usize >= self.code.len() => {
                    return Err(contract("relocation references code outside the image"))
                }
                _ => (),
            }
            relocated.push((relocation.offset, relocation.offset + width));
        }
        relocated.sort_unstable();
        if relocated.windows(2).any(|pair| pair[0].1 > pair[1].0) {
            return Err(contract("overlapping relocations"));
        }
        let refs = request.managed_abi.references;
        let mut maps = HashSet::new();
        for map in &self.stack_maps {
            if map.native_offset as usize >= self.code.len()
                || map.native_offset % instruction_alignment != 0
                || !maps.insert(map.native_offset)
            {
                return Err(contract("invalid or duplicate safepoint location"));
            }
            let mut locations = HashSet::new();
            let mut slots = Vec::new();
            for root in &map.roots {
                if !locations.insert(root.location) {
                    return Err(contract("duplicate root location in stack map"));
                }
                let size = root.kind.size(refs);
                match root.location {
                    RootLocation::Stack(offset) => {
                        range(offset, size, self.frame_size as usize)?;
                        if offset % root.kind.alignment(refs) != 0 {
                            return Err(contract("unaligned native stack root"));
                        }
                        slots.push((offset, offset + size));
                    }
                    RootLocation::Register(register) => {
                        if !self.target.valid_register(register)
                            || size > self.target.pointer_size()
                        {
                            return Err(contract(
                                "invalid register or managed root too large for one register",
                            ));
                        }
                    }
                }
            }
            slots.sort_unstable();
            if slots.windows(2).any(|pair| pair[0].1 > pair[1].0) {
                return Err(contract("overlapping native stack roots"));
            }
        }
        let mut calls = HashSet::new();
        for call in &self.call_sites {
            if call.native_offset as usize >= self.code.len()
                || call.native_offset % instruction_alignment != 0
                || !calls.insert(call.native_offset)
            {
                return Err(contract("invalid or duplicate call site"));
            }
            let may_collect = match &call.target {
                CallSiteTarget::Managed(_) => true,
                CallSiteTarget::Helper(id) => {
                    helpers
                        .get(id)
                        .ok_or_else(|| contract("call site references undeclared helper"))?
                        .may_collect
                }
            };
            if may_collect && !maps.contains(&call.native_offset) {
                return Err(contract("collecting call has no GC stack map"));
            }
        }
        let mut unwind_ranges = Vec::new();
        for unwind in &self.unwind {
            code_range(unwind.code_start, unwind.code_end, self.code.len())?;
            match unwind.format {
                UnwindFormat::WindowsX64
                    if self.target
                        != (Target {
                            isa: InstructionSet::X86_64,
                            abi: PlatformAbi::Windows,
                        }) =>
                {
                    return Err(contract("Windows x64 unwind data on another ABI"))
                }
                UnwindFormat::WindowsArm64
                    if self.target
                        != (Target {
                            isa: InstructionSet::Aarch64,
                            abi: PlatformAbi::Windows,
                        }) =>
                {
                    return Err(contract("Windows Arm64 unwind data on another ABI"))
                }
                UnwindFormat::DwarfCfi if self.target.abi == PlatformAbi::Windows => {
                    return Err(contract("DWARF unwind data on a Windows ABI"))
                }
                UnwindFormat::FramelessLeaf => {
                    if self.frame_size != 0
                        || self.call_sites.iter().any(|c| {
                            c.native_offset >= unwind.code_start
                                && c.native_offset < unwind.code_end
                        })
                        || !unwind.data.is_empty()
                    {
                        return Err(contract("frameless-leaf unwind contract is not satisfied"));
                    }
                }
                _ => (),
            }
            if unwind.format != UnwindFormat::FramelessLeaf && unwind.data.is_empty() {
                return Err(contract("missing unwind payload"));
            }
            unwind_ranges.push((unwind.code_start, unwind.code_end));
        }
        unwind_ranges.sort_unstable();
        if unwind_ranges.is_empty()
            || unwind_ranges[0].0 != 0
            || unwind_ranges.last().map(|x| x.1) != Some(self.code.len() as u32)
            || unwind_ranges.windows(2).any(|v| v[0].1 != v[1].0)
        {
            return Err(contract(
                "unwind ranges must cover the native image without gaps or overlap",
            ));
        }
        let mut covered = HashSet::new();
        for exception in &self.exceptions {
            let il = request
                .body
                .exception_clauses
                .get(exception.il_clause_index as usize)
                .ok_or_else(|| contract("native EH region has no IL clause"))?;
            code_range(exception.try_start, exception.try_end, self.code.len())?;
            code_range(
                exception.handler_start,
                exception.handler_end,
                self.code.len(),
            )?;
            if [
                exception.try_start,
                exception.try_end,
                exception.handler_start,
                exception.handler_end,
            ]
            .iter()
            .any(|offset| offset % instruction_alignment != 0)
            {
                return Err(contract("native exception region is misaligned"));
            }
            match (exception.filter_entry, &il.kind) {
                (Some(offset), ExceptionKind::Filter(_))
                    if (offset as usize) < self.code.len()
                        && offset % instruction_alignment == 0 =>
                {
                    ()
                }
                (None, ExceptionKind::Catch(_) | ExceptionKind::Finally | ExceptionKind::Fault) => {
                    ()
                }
                _ => {
                    return Err(contract(
                        "native exception filter disagrees with its IL clause",
                    ))
                }
            }
            covered.insert(exception.il_clause_index as usize);
        }
        if covered.len() != request.body.exception_clauses.len() {
            return Err(contract("compiled output omits IL exception clauses"));
        }
        let mut mapped_entry = false;
        for mapping in &self.il_map {
            if mapping.il_offset as usize >= request.body.code.len()
                || mapping.native_offset as usize >= self.code.len()
                || mapping.native_offset % instruction_alignment != 0
            {
                return Err(contract("invalid IL/native mapping"));
            }
            if mapping.native_offset == self.entry {
                mapped_entry = true;
            }
        }
        if !mapped_entry {
            return Err(contract("native entry has no IL mapping"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::TypeSig;
    fn request() -> MethodCompilation {
        MethodCompilation {
            method: MethodHandle::new(0, 0x06000001),
            signature: MethodSig {
                has_this: false,
                explicit_this: false,
                generic_arity: 0,
                params: vec![],
                return_type: TypeSig::Void,
                calling_convention: 0,
                sentinel: None,
            },
            body: MethodBody {
                max_stack: 0,
                init_locals: false,
                locals: vec![],
                code: vec![0x2a],
                exception_clauses: vec![],
            },
            target: Target {
                isa: InstructionSet::X86_64,
                abi: PlatformAbi::SystemV,
            },
            managed_abi: ManagedAbi {
                version: 1,
                references: ReferenceLayout {
                    object_size: 16,
                    object_alignment: 8,
                    byref_size: 24,
                    byref_alignment: 8,
                },
                hidden_arguments: vec![AbiValue::NativePointer],
                signature: AbiSignature {
                    convention: CallingConvention::RuntimeManaged,
                    parameters: vec![],
                    return_value: AbiValue::Void,
                },
            },
            type_layouts: vec![],
            gc_roots: GcFrameLayout {
                arguments: vec![],
                locals: vec![],
                evaluation_points: vec![],
            },
            helpers: vec![],
        }
    }
    fn leaf(r: &MethodCompilation) -> CompiledMethod {
        CompiledMethod {
            method: r.method.clone(),
            target: r.target,
            abi_version: r.managed_abi.version,
            code: vec![0xc3],
            entry: 0,
            frame_size: 0,
            relocations: vec![],
            stack_maps: vec![],
            call_sites: vec![],
            exceptions: vec![],
            unwind: vec![UnwindInfo {
                code_start: 0,
                code_end: 1,
                format: UnwindFormat::FramelessLeaf,
                data: vec![],
            }],
            il_map: vec![IlNativeMap {
                il_offset: 0,
                native_offset: 0,
            }],
        }
    }
    #[test]
    fn absent_compiler_reports_unsupported() {
        assert!(matches!(
            compile_checked(&InterpreterOnly, &request()),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            InterpreterOnly.compile(&request()),
            Err(Error::Unsupported(_))
        ));
    }
    #[test]
    fn well_formed_inert_leaf_description_is_accepted() {
        let r = request();
        r.validate().unwrap();
        leaf(&r).validate_against(&r).unwrap();
    }
    #[test]
    fn rejects_bad_entry_abi_and_relocations() {
        let r = request();
        let mut c = leaf(&r);
        c.entry = 1;
        assert!(c.validate_against(&r).is_err());
        let mut c = leaf(&r);
        c.abi_version = 2;
        assert!(c.validate_against(&r).is_err());
        let mut c = leaf(&r);
        c.relocations.push(Relocation {
            offset: 0,
            kind: RelocationKind::AbsolutePointer,
            target: Symbol::Helper(HelperId(9)),
            addend: 0,
        });
        assert!(c.validate_against(&r).is_err());
    }
    #[test]
    fn rejects_missing_gc_maps_and_oversized_register_roots() {
        let mut r = request();
        r.helpers.push(HostHelperAbi {
            id: HelperId(1),
            symbol: "allocate".into(),
            signature: AbiSignature {
                convention: CallingConvention::TargetC,
                parameters: vec![],
                return_value: AbiValue::ObjectReference,
            },
            may_collect: true,
            may_throw: true,
        });
        let mut c = leaf(&r);
        c.call_sites.push(CallSite {
            native_offset: 0,
            target: CallSiteTarget::Helper(HelperId(1)),
        });
        assert!(c.validate_against(&r).is_err());
        c.stack_maps.push(StackMap {
            native_offset: 0,
            roots: vec![StackRoot {
                location: RootLocation::Register(0),
                kind: RootKind::Object,
            }],
        });
        assert!(c.validate_against(&r).is_err());
        c.frame_size = 16;
        c.stack_maps[0].roots[0].location = RootLocation::Stack(0);
        c.unwind[0].format = UnwindFormat::RuntimeDescriptor;
        c.unwind[0].data = vec![1];
        c.validate_against(&r).unwrap();
    }
    #[test]
    fn aggregate_reference_layout_must_include_embedded_fields() {
        let mut r = request();
        let ty = TypeHandle::new(0, 0x02000001);
        r.type_layouts.push(TypeLayout {
            ty: ty.clone(),
            layout: ValueLayout {
                size: 16,
                alignment: 8,
                references: vec![],
            },
            fields: vec![FieldPlacement {
                field: FieldHandle::new(0, 0x04000001, ty),
                offset: 0,
                layout: ValueLayout {
                    size: 16,
                    alignment: 8,
                    references: vec![GcField {
                        offset: 0,
                        kind: RootKind::Object,
                    }],
                },
            }],
        });
        assert!(r.validate().is_err());
        r.type_layouts[0].layout.references.push(GcField {
            offset: 0,
            kind: RootKind::Object,
        });
        r.validate().unwrap();
    }
    #[test]
    fn aarch64_requires_instruction_and_relocation_alignment() {
        let mut r = request();
        r.target = Target {
            isa: InstructionSet::Aarch64,
            abi: PlatformAbi::Aapcs64,
        };
        let mut c = leaf(&r);
        assert!(c.validate_against(&r).is_err());
        c.code = vec![0xc0, 0x03, 0x5f, 0xd6];
        c.unwind[0].code_end = 4;
        c.validate_against(&r).unwrap();
        c.relocations.push(Relocation {
            offset: 1,
            kind: RelocationKind::Aarch64Call26,
            target: Symbol::CodeOffset(0),
            addend: 0,
        });
        assert!(c.validate_against(&r).is_err());
    }
}
