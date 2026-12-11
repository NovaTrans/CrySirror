// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! The decoded page scheduler (`0x315a0`) of the implemented title archive.
//!
//! GENERATED from a static read of the installed `game.exe` (SHA-256
//! `9c5f86d6448d4767ce56bd10c10f85fc30f4ca23be909268f28445fb4bd5da67`);
//! the program is never executed and no game data is stored, only RVAs and the
//! immediate words the case bodies write. Regenerate with the walker described
//! in `docs/native-api/pasture.md` §11 (dispatch walk + case-body decode).
//!
//! The scheduler is one function, two dispatch phases:
//!
//! * phase [`Phase::Page`] is the `cmp edx, <page VA>` spine starting at RVA
//!   `0x315c6` (196 keys). A case body runs from its branch target to the
//!   shared tail `0x35f1a`; every linear body ends there.
//! * phase [`Phase::Tail`] is the `cmp eax, <page VA>` spine at `0x35f1a`
//!   (67 keys), keyed on the same page base (`[obj+0x0c]`). Phase 1 always
//!   falls through into it, and a page base outside phase 1 still runs its
//!   phase-2 row.
//!
//! A row is `linear` when its case body has no branch inside and no computed
//! page: its [`Op`] list is the whole effect, in instruction order. A row is
//! `open` when the body branches on game state (a loop or a guard) or loads a
//! page from a register (`cmovge`, RVA `0x35ea5`); the row then carries its
//! body RVA and fails by name instead of applying a partial effect.

/// Which dispatch spine a row belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The `cmp edx` spine at `0x315c6` (presentation effects).
    Page,
    /// The `cmp eax` spine at `0x35f1a` (same key, second layer).
    Tail,
}

/// One measured operation of a linear case body, in native order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// A `sound\se|bgm\%d.wav` load: the site is the `call 0x406e60` RVA
    /// (the player call `0x406fd0` follows it natively).
    Se { site: u32 },
    /// A `0x431120` page load; `page` is the pushed page base (a raw VA,
    /// not an RVA).
    Load { page: u32, site: u32 },
    /// A `0x407190` effect-object reset; `anchor` is the immediate `ecx`
    /// object start when the body moves one in, `None` when it computes
    /// the pointer (e.g. `ecx = esi + 0xb0`).
    Reset { anchor: Option<u32>, site: u32 },
    /// `mov dword ptr [addr], value` (floats keep their bit pattern).
    Store { addr: u32, value: u32, site: u32 },
    /// A measured call into a helper the port does not model; carried
    /// verbatim so a linear row never drops an effect.
    Call { target: u32, site: u32, ecx: Option<u32>, args: &'static [u32] },
}

/// Why a row is not applied (a precise named `Open`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenKind {
    /// The body loops or guards on game state (a branch inside the body).
    Guarded,
    /// The body loads a page from a computed register (`cmovge` at
    /// `0x35ea5`), so the page is not a static operand.
    ComputedPage,
}

/// One dispatch key of the page scheduler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    /// Dispatch key: page base VA (`[obj+0x0c]`).
    pub page_rva: u32,
    /// The `cmp <reg>, <key>` RVA that dispatches this key.
    pub case_rva: u32,
    /// The case body entry RVA (the branch target).
    pub body_rva: u32,
    /// Which spine (`Page` or `Tail`).
    pub phase: Phase,
    /// The measured operations, in order; empty for an open row.
    pub ops: &'static [Op],
    /// `Some` for a body the port cannot reproduce statically.
    pub open: Option<OpenKind>,
}

/// Every decoded key of the page scheduler, phase-1 spine order first.
pub const ROWS: [Row; 263] = [
    // -- phase1 --
    Row { page_rva: 0x488a78, case_rva: 0x315c6, body_rva: 0x315ce, phase: Phase::Page, ops: &[Op::Se { site: 0x315e9 }, Op::Store { addr: 0xc4bdf6c, value: 0x1, site: 0x315fa }, Op::Reset { anchor: Some(0xc4bdfe4), site: 0x31600 }, Op::Store { addr: 0xc4bdffc, value: 0x1, site: 0x31605 }, Op::Store { addr: 0xc4bdfe4, value: 0x43dc0000, site: 0x3160b }, Op::Store { addr: 0xc4bdfe8, value: 0x43ff0000, site: 0x31615 }, Op::Store { addr: 0xc4bdff4, value: 0x3f800000, site: 0x3161f }], open: None },
    Row { page_rva: 0x488e38, case_rva: 0x3162e, body_rva: 0x31636, phase: Phase::Page, ops: &[Op::Load { page: 0x488d18, site: 0x31640 }], open: None },
    Row { page_rva: 0x488d18, case_rva: 0x3164a, body_rva: 0x31652, phase: Phase::Page, ops: &[Op::Se { site: 0x3166d }, Op::Store { addr: 0xc4bdf6c, value: 0x2, site: 0x3167e }, Op::Store { addr: 0xc4bc340, value: 0x2, site: 0x31688 }, Op::Store { addr: 0xc4bdf78, value: 0x1, site: 0x31692 }, Op::Reset { anchor: Some(0xc4be030), site: 0x31698 }, Op::Store { addr: 0xc4be030, value: 0x44200000, site: 0x3169d }, Op::Store { addr: 0xc4be034, value: 0x44290000, site: 0x316a7 }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x31c1d }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31c23 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31c2d }], open: None },
    Row { page_rva: 0x488538, case_rva: 0x316b6, body_rva: 0x316be, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bc31c, value: 0x0, site: 0x316be }, Op::Store { addr: 0xc4bdf5c, value: 0x1, site: 0x316c8 }, Op::Store { addr: 0xc4bdf68, value: 0x2, site: 0x316ce }, Op::Store { addr: 0xc4bdfb8, value: 0xff, site: 0x316d8 }], open: None },
    Row { page_rva: 0x488910, case_rva: 0x316e7, body_rva: 0x316ef, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf78, value: 0x1, site: 0x316f4 }, Op::Store { addr: 0xc4bdf6c, value: 0x3, site: 0x316fa }, Op::Reset { anchor: Some(0xc4be030), site: 0x31704 }, Op::Store { addr: 0xc4be034, value: 0x43590000, site: 0x31709 }, Op::Store { addr: 0xc4be030, value: 0x4496e000, site: 0x31c13 }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x31c1d }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31c23 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31c2d }], open: None },
    Row { page_rva: 0x488b20, case_rva: 0x31718, body_rva: 0x31720, phase: Phase::Page, ops: &[Op::Call { target: 0x7b50, site: 0x3172b, ecx: Some(0xc4bc2e0), args: &[0x1, 0x0, 0x1] }, Op::Store { addr: 0xc4bdf5c, value: 0x2, site: 0x31737 }, Op::Call { target: 0x45450, site: 0x31741, ecx: Some(0xc4bdf58), args: &[0x4] }, Op::Store { addr: 0xc4bdf6c, value: 0x4, site: 0x3174b }, Op::Reset { anchor: Some(0xc4be030), site: 0x31755 }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x31c1d }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31c23 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31c2d }], open: None },
    Row { page_rva: 0x4891b0, case_rva: 0x3177f, body_rva: 0x31787, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x8, site: 0x31787 }, Op::Store { addr: 0xc4bdf74, value: 0x5, site: 0x31791 }], open: None },
    Row { page_rva: 0x488220, case_rva: 0x317a0, body_rva: 0x317a8, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0x5, site: 0x317ad }, Op::Reset { anchor: Some(0xc4be030), site: 0x317b7 }, Op::Store { addr: 0xc4be034, value: 0x442a4000, site: 0x317bc }, Op::Store { addr: 0xc4be030, value: 0x4496e000, site: 0x31c13 }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x31c1d }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31c23 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31c2d }], open: None },
    Row { page_rva: 0x4883e8, case_rva: 0x317cb, body_rva: 0x317d3, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0x6, site: 0x317d8 }, Op::Store { addr: 0xc4bc340, value: 0x1, site: 0x317e2 }, Op::Reset { anchor: Some(0xc4be030), site: 0x317e8 }, Op::Store { addr: 0xc4be030, value: 0x44200000, site: 0x317ed }, Op::Store { addr: 0xc4be034, value: 0x44290000, site: 0x317f7 }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x31c1d }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31c23 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31c2d }], open: None },
    Row { page_rva: 0x487cb0, case_rva: 0x31806, body_rva: 0x3180e, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bcf38, value: 0xfffffffe, site: 0x3180e }, Op::Store { addr: 0xc4bcf8c, value: 0x1, site: 0x31818 }], open: None },
    Row { page_rva: 0x487e90, case_rva: 0x31823, body_rva: 0x3182b, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0x7, site: 0x31830 }, Op::Reset { anchor: Some(0xc4be030), site: 0x3183a }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x3183f }, Op::Store { addr: 0xc4be030, value: 0x4445c000, site: 0x31845 }, Op::Store { addr: 0xc4be034, value: 0x42e00000, site: 0x3184f }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31859 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31863 }, Op::Store { addr: 0xc4bcf38, value: 0x1, site: 0x3186d }], open: None },
    Row { page_rva: 0x487de8, case_rva: 0x31878, body_rva: 0x31880, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0x8, site: 0x31885 }, Op::Reset { anchor: Some(0xc4be030), site: 0x3188f }, Op::Store { addr: 0xc4be030, value: 0x43a70000, site: 0x31894 }, Op::Store { addr: 0xc4be034, value: 0x43ad0000, site: 0x3189e }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x31c1d }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31c23 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31c2d }], open: None },
    Row { page_rva: 0x4892d0, case_rva: 0x318ad, body_rva: 0x318b5, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0x9, site: 0x318ba }, Op::Reset { anchor: Some(0xc4be030), site: 0x318c4 }, Op::Store { addr: 0xc4be030, value: 0x44940000, site: 0x318c9 }, Op::Store { addr: 0xc4be034, value: 0x43220000, site: 0x318d3 }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x31c1d }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31c23 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31c2d }], open: None },
    Row { page_rva: 0x487d40, case_rva: 0x318e2, body_rva: 0x318ee, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x488f58, case_rva: 0x3199f, body_rva: 0x319a7, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bcf38, value: 0x4, site: 0x319a7 }], open: None },
    Row { page_rva: 0x489000, case_rva: 0x319b6, body_rva: 0x319be, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0xb, site: 0x319c3 }, Op::Reset { anchor: Some(0xc4be030), site: 0x319cd }, Op::Store { addr: 0xc4be030, value: 0x44940000, site: 0x319d2 }, Op::Store { addr: 0xc4be034, value: 0x438d0000, site: 0x319dc }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x31c1d }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31c23 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31c2d }], open: None },
    Row { page_rva: 0x487ed8, case_rva: 0x319eb, body_rva: 0x319f3, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bcf94, value: 0x0, site: 0x319fd }, Op::Store { addr: 0xc4bcf90, value: 0x0, site: 0x31a07 }, Op::Load { page: 0x4894f8, site: 0x31a11 }, Op::Store { addr: 0xc4bdf58, value: 0x2, site: 0x31a16 }], open: None },
    Row { page_rva: 0x4894f8, case_rva: 0x31a25, body_rva: 0x31a2d, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bcf38, value: 0xfffffffe, site: 0x31a2d }, Op::Store { addr: 0xc4bcf8c, value: 0x2, site: 0x31a37 }], open: None },
    Row { page_rva: 0x4880a0, case_rva: 0x31a46, body_rva: 0x31a4e, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0xd, site: 0x31a55 }, Op::Store { addr: 0xc4bdf5c, value: 0x2, site: 0x31a5f }, Op::Call { target: 0x45450, site: 0x31a69, ecx: Some(0xc4bdf58), args: &[0x1] }], open: None },
    Row { page_rva: 0x488d78, case_rva: 0x31a73, body_rva: 0x31a7f, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x488268, case_rva: 0x31b16, body_rva: 0x31b1e, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x31b1e }, Op::Store { addr: 0xc4bc2f0, value: 0x3, site: 0x31b24 }, Op::Store { addr: 0xc4bc2f4, value: 0xb, site: 0x31b2e }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x35f10 }], open: None },
    Row { page_rva: 0x489048, case_rva: 0x31b3d, body_rva: 0x31b45, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bcf38, value: 0x1, site: 0x31b4a }, Op::Store { addr: 0xc4bcfc4, value: 0x2, site: 0x31b50 }, Op::Store { addr: 0xc4bcfc0, value: 0x0, site: 0x31b5a }, Op::Store { addr: 0xc4bdf6c, value: 0xe, site: 0x31b64 }, Op::Reset { anchor: Some(0xc4be030), site: 0x31b6e }, Op::Store { addr: 0xc4be030, value: 0x43970000, site: 0x31b73 }, Op::Store { addr: 0xc4be034, value: 0x440a8000, site: 0x31b7d }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x31c1d }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31c23 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31c2d }], open: None },
    Row { page_rva: 0x487fc8, case_rva: 0x31b8c, body_rva: 0x31b94, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x2, site: 0x31b94 }, Op::Store { addr: 0xc4bc2f4, value: 0x1, site: 0x31b9e }, Op::Store { addr: 0xc4bc2f0, value: 0x4, site: 0x35f06 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x35f10 }], open: None },
    Row { page_rva: 0x488340, case_rva: 0x31ba9, body_rva: 0x31bb1, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0xf, site: 0x31bb1 }, Op::Reset { anchor: Some(0xc4be030), site: 0x31c04 }, Op::Store { addr: 0xc4be034, value: 0x43958000, site: 0x31c09 }, Op::Store { addr: 0xc4be030, value: 0x4496e000, site: 0x31c13 }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x31c1d }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31c23 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31c2d }], open: None },
    Row { page_rva: 0x488ad8, case_rva: 0x31bbd, body_rva: 0x31bc5, phase: Phase::Page, ops: &[Op::Load { page: 0x488ec8, site: 0x31bcf }, Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x31bd4 }, Op::Store { addr: 0xc4bdf88, value: 0x0, site: 0x31bde }], open: None },
    Row { page_rva: 0x488ec8, case_rva: 0x31bed, body_rva: 0x31bf5, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0x10, site: 0x31bf5 }, Op::Reset { anchor: Some(0xc4be030), site: 0x31c04 }, Op::Store { addr: 0xc4be034, value: 0x43958000, site: 0x31c09 }, Op::Store { addr: 0xc4be030, value: 0x4496e000, site: 0x31c13 }, Op::Store { addr: 0xc4be048, value: 0x1, site: 0x31c1d }, Op::Store { addr: 0xc4be050, value: 0xff, site: 0x31c23 }, Op::Store { addr: 0xc4be03c, value: 0x3f800000, site: 0x31c2d }], open: None },
    Row { page_rva: 0x48b088, case_rva: 0x31c3c, body_rva: 0x31c48, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x489570, case_rva: 0x31d6f, body_rva: 0x31d77, phase: Phase::Page, ops: &[Op::Load { page: 0x48aaa0, site: 0x31d81 }, Op::Store { addr: 0xc4bdf58, value: 0x4, site: 0x31d86 }], open: None },
    Row { page_rva: 0x489540, case_rva: 0x31d95, body_rva: 0x35ef2, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x5, site: 0x35ef2 }, Op::Store { addr: 0xc4bc2f4, value: 0x2, site: 0x35efc }, Op::Store { addr: 0xc4bc2f0, value: 0x4, site: 0x35f06 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x35f10 }], open: None },
    Row { page_rva: 0x48a2c0, case_rva: 0x31da1, body_rva: 0x35ef2, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x5, site: 0x35ef2 }, Op::Store { addr: 0xc4bc2f4, value: 0x2, site: 0x35efc }, Op::Store { addr: 0xc4bc2f0, value: 0x4, site: 0x35f06 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x35f10 }], open: None },
    Row { page_rva: 0x489ea0, case_rva: 0x31dad, body_rva: 0x31db5, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48b5b0, case_rva: 0x31df4, body_rva: 0x31dfc, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4899c0, case_rva: 0x31e40, body_rva: 0x31e48, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48a9f8, case_rva: 0x31e7b, body_rva: 0x31e87, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48b658, case_rva: 0x31fd7, body_rva: 0x33a12, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x33a12 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x33a1c }], open: None },
    Row { page_rva: 0x48a218, case_rva: 0x31fe3, body_rva: 0x31fef, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48a6b0, case_rva: 0x32114, body_rva: 0x32120, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48a398, case_rva: 0x321d9, body_rva: 0x321e1, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x3, site: 0x321e1 }, Op::Store { addr: 0xc4beb98, value: 0x0, site: 0x321eb }], open: None },
    Row { page_rva: 0x489b88, case_rva: 0x321fa, body_rva: 0x32202, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x0, site: 0x32202 }, Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x3220c }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x32216 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x32220 }], open: None },
    Row { page_rva: 0x48b340, case_rva: 0x3222f, body_rva: 0x35eaf, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48b430, case_rva: 0x3223b, body_rva: 0x35ec4, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48aea8, case_rva: 0x32247, body_rva: 0x32253, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48b8c8, case_rva: 0x32300, body_rva: 0x32528, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x32528 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x32532 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x3253c }], open: None },
    Row { page_rva: 0x490080, case_rva: 0x3230c, body_rva: 0x32528, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x32528 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x32532 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x3253c }], open: None },
    Row { page_rva: 0x491c28, case_rva: 0x32318, body_rva: 0x32528, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x32528 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x32532 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x3253c }], open: None },
    Row { page_rva: 0x48b508, case_rva: 0x32324, body_rva: 0x33a1c, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x33a1c }], open: None },
    Row { page_rva: 0x48aa28, case_rva: 0x32330, body_rva: 0x3233c, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4895e8, case_rva: 0x32469, body_rva: 0x32471, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48b928, case_rva: 0x324b6, body_rva: 0x35e8b, phase: Phase::Page, ops: &[], open: Some(OpenKind::ComputedPage) },
    Row { page_rva: 0x48ac08, case_rva: 0x324c2, body_rva: 0x35e8b, phase: Phase::Page, ops: &[], open: Some(OpenKind::ComputedPage) },
    Row { page_rva: 0x48b988, case_rva: 0x324ce, body_rva: 0x35db4, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48b748, case_rva: 0x324da, body_rva: 0x35db4, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48b700, case_rva: 0x324e6, body_rva: 0x33a1c, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x33a1c }], open: None },
    Row { page_rva: 0x48ada0, case_rva: 0x324f2, body_rva: 0x33a1c, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x33a1c }], open: None },
    Row { page_rva: 0x48b5f8, case_rva: 0x324fe, body_rva: 0x33a1c, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x33a1c }], open: None },
    Row { page_rva: 0x489c60, case_rva: 0x3250a, body_rva: 0x33a1c, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x33a1c }], open: None },
    Row { page_rva: 0x48a9c8, case_rva: 0x32516, body_rva: 0x3251e, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x5, site: 0x3251e }, Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x32528 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x32532 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x3253c }], open: None },
    Row { page_rva: 0x48a620, case_rva: 0x3254b, body_rva: 0x32557, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48a8a8, case_rva: 0x32621, body_rva: 0x32629, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48a290, case_rva: 0x326a7, body_rva: 0x35d09, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48aad0, case_rva: 0x326b3, body_rva: 0x35d15, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48ac68, case_rva: 0x326bf, body_rva: 0x35c60, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48ae48, case_rva: 0x326cb, body_rva: 0x35c60, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48acb0, case_rva: 0x326d7, body_rva: 0x35c60, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48b178, case_rva: 0x326e3, body_rva: 0x35c60, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48a980, case_rva: 0x326ef, body_rva: 0x35c60, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48a1d0, case_rva: 0x326fb, body_rva: 0x35c60, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48a770, case_rva: 0x32707, body_rva: 0x35c60, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48b268, case_rva: 0x32713, body_rva: 0x35c60, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48b568, case_rva: 0x3271f, body_rva: 0x35c60, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48ba90, case_rva: 0x3272b, body_rva: 0x32737, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48a7b8, case_rva: 0x327d3, body_rva: 0x327df, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48b010, case_rva: 0x32905, body_rva: 0x32911, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48a158, case_rva: 0x329d9, body_rva: 0x329e5, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48a320, case_rva: 0x32b5b, body_rva: 0x35cf0, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x35cf0 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x35cfa }, Op::Call { target: 0x7b50, site: 0x34acc, ecx: Some(0xc4bc2e0), args: &[0x1, 0x0, 0x1] }], open: None },
    Row { page_rva: 0x48ab48, case_rva: 0x32b67, body_rva: 0x35ab7, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48a548, case_rva: 0x32b73, body_rva: 0x35ab7, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48a0c8, case_rva: 0x32b7f, body_rva: 0x32b8b, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x489ca8, case_rva: 0x32c18, body_rva: 0x32c24, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x484ba8, case_rva: 0x32d74, body_rva: 0x32d80, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x484ea8, case_rva: 0x32e26, body_rva: 0x359a8, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x484e00, case_rva: 0x32e32, body_rva: 0x359a8, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x484cc8, case_rva: 0x32e3e, body_rva: 0x359a8, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x484d10, case_rva: 0x32e4a, body_rva: 0x359a8, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x484c20, case_rva: 0x32e56, body_rva: 0x359a8, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x485028, case_rva: 0x32e62, body_rva: 0x3590b, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x485088, case_rva: 0x32e6e, body_rva: 0x3590b, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x484ae8, case_rva: 0x32e7a, body_rva: 0x357ce, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x484b18, case_rva: 0x32e86, body_rva: 0x357ce, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x484a88, case_rva: 0x32e92, body_rva: 0x357ce, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x484b48, case_rva: 0x32e9e, body_rva: 0x357ce, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x484ab8, case_rva: 0x32eaa, body_rva: 0x357ce, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48e958, case_rva: 0x32eb6, body_rva: 0x354f8, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48e2c8, case_rva: 0x32ec2, body_rva: 0x354f8, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48f5d0, case_rva: 0x32ece, body_rva: 0x354f8, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48f4e0, case_rva: 0x32eda, body_rva: 0x354f8, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48d680, case_rva: 0x32ee6, body_rva: 0x354f8, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48ec70, case_rva: 0x32ef2, body_rva: 0x354fd, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x490920, case_rva: 0x32efe, body_rva: 0x3534c, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x490500, case_rva: 0x32f0a, body_rva: 0x35334, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48fd68, case_rva: 0x32f16, body_rva: 0x3534c, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x490308, case_rva: 0x32f22, body_rva: 0x3534c, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x490ba8, case_rva: 0x32f2e, body_rva: 0x3534c, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48e7a8, case_rva: 0x32f3a, body_rva: 0x32f46, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48f1c8, case_rva: 0x33082, body_rva: 0x3308e, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48e148, case_rva: 0x3310c, body_rva: 0x33114, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0xc, site: 0x3311b }, Op::Store { addr: 0xc4bd30c, value: 0x0, site: 0x3312c }], open: None },
    Row { page_rva: 0x48d230, case_rva: 0x3313b, body_rva: 0x33143, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x11, site: 0x33143 }, Op::Store { addr: 0xc4be12c, value: 0x2, site: 0x3314d }, Op::Store { addr: 0xc4bcddc, value: 0x0, site: 0x33157 }, Op::Store { addr: 0xc4bcde0, value: 0x0, site: 0x33161 }], open: None },
    Row { page_rva: 0x4900c8, case_rva: 0x33170, body_rva: 0x3317c, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x490d58, case_rva: 0x3327c, body_rva: 0x35298, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4952e8, case_rva: 0x33288, body_rva: 0x35298, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x497aa8, case_rva: 0x33294, body_rva: 0x35298, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x49bf18, case_rva: 0x332a0, body_rva: 0x35298, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x490860, case_rva: 0x332ac, body_rva: 0x35189, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x494700, case_rva: 0x332b8, body_rva: 0x35189, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x497b38, case_rva: 0x332c4, body_rva: 0x35189, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x49a328, case_rva: 0x332d0, body_rva: 0x35189, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48a3f8, case_rva: 0x332dc, body_rva: 0x35189, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4901d0, case_rva: 0x332e8, body_rva: 0x35189, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4932c0, case_rva: 0x332f4, body_rva: 0x35189, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x494e98, case_rva: 0x33300, body_rva: 0x35189, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x498678, case_rva: 0x3330c, body_rva: 0x35189, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x49b4c8, case_rva: 0x33318, body_rva: 0x35189, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x49d208, case_rva: 0x33324, body_rva: 0x35189, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x491d18, case_rva: 0x33330, body_rva: 0x35117, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x492228, case_rva: 0x3333c, body_rva: 0x35108, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bc4f4, value: 0xffffffff, site: 0x35108 }, Op::Call { target: 0x7b50, site: 0x34acc, ecx: Some(0xc4bc2e0), args: &[0x1, 0x0, 0x1] }], open: None },
    Row { page_rva: 0x491f40, case_rva: 0x33348, body_rva: 0x35083, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x492618, case_rva: 0x33354, body_rva: 0x35083, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x491b80, case_rva: 0x33360, body_rva: 0x34ffc, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x492948, case_rva: 0x3336c, body_rva: 0x34ffc, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x491e38, case_rva: 0x33378, body_rva: 0x33384, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x491b08, case_rva: 0x3346f, body_rva: 0x34e2e, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x492ab0, case_rva: 0x3347b, body_rva: 0x34e2e, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x494c40, case_rva: 0x33487, body_rva: 0x34ce8, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x494550, case_rva: 0x33493, body_rva: 0x34ce8, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x494058, case_rva: 0x3349f, body_rva: 0x34ce8, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x495630, case_rva: 0x334ab, body_rva: 0x34ce8, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4955a0, case_rva: 0x334b7, body_rva: 0x34ccd, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4955e8, case_rva: 0x334c3, body_rva: 0x34ccd, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x494010, case_rva: 0x334cf, body_rva: 0x34ccd, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x495378, case_rva: 0x334db, body_rva: 0x34bf5, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4997b8, case_rva: 0x334e7, body_rva: 0x34bf5, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4a1648, case_rva: 0x334f3, body_rva: 0x34bf5, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4948c8, case_rva: 0x334ff, body_rva: 0x3350b, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x493b18, case_rva: 0x335f7, body_rva: 0x335ff, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x335ff }, Op::Store { addr: 0xc4cf040, value: 0x2, site: 0x34199 }, Op::Store { addr: 0xc4cf044, value: 0x1, site: 0x341a3 }, Op::Call { target: 0x3fac0, site: 0x341a9, ecx: Some(0xc4bc2e0), args: &[0xa9] }], open: None },
    Row { page_rva: 0x494148, case_rva: 0x3360e, body_rva: 0x33616, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x493e90, case_rva: 0x3368b, body_rva: 0x33693, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x33693 }, Op::Store { addr: 0xc4bc2f0, value: 0x5, site: 0x33699 }, Op::Store { addr: 0xc4bc2f4, value: 0x0, site: 0x336a3 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x35f10 }], open: None },
    Row { page_rva: 0x4942c8, case_rva: 0x336b2, body_rva: 0x34ad6, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x495c18, case_rva: 0x336be, body_rva: 0x34ad6, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4989a8, case_rva: 0x336ca, body_rva: 0x336d2, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x496bf0, case_rva: 0x33748, body_rva: 0x33754, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4987e0, case_rva: 0x337d9, body_rva: 0x337e1, phase: Phase::Page, ops: &[Op::Call { target: 0x1a2f0, site: 0x337e8, ecx: Some(0xc4bc2e0), args: &[0x6] }], open: None },
    Row { page_rva: 0x4977a8, case_rva: 0x337f2, body_rva: 0x337fa, phase: Phase::Page, ops: &[Op::Call { target: 0x76f0, site: 0x33805, ecx: Some(0xc4bc2e0), args: &[] }, Op::Store { addr: 0xc4bc578, value: 0xffffffff, site: 0x3380a }], open: None },
    Row { page_rva: 0x497ca0, case_rva: 0x33819, body_rva: 0x33821, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bc578, value: 0xffffffff, site: 0x33821 }, Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x3382b }, Op::Store { addr: 0xc4cf040, value: 0x2, site: 0x34199 }, Op::Store { addr: 0xc4cf044, value: 0x1, site: 0x341a3 }, Op::Call { target: 0x3fac0, site: 0x341a9, ecx: Some(0xc4bc2e0), args: &[0xa9] }], open: None },
    Row { page_rva: 0x495f18, case_rva: 0x3383a, body_rva: 0x33842, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x496338, case_rva: 0x3386c, body_rva: 0x33878, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x496050, case_rva: 0x33934, body_rva: 0x3393c, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x495e10, case_rva: 0x339a9, body_rva: 0x339b5, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x496a40, case_rva: 0x33a2b, body_rva: 0x33a37, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x496ea8, case_rva: 0x33ae0, body_rva: 0x34a88, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x498840, case_rva: 0x33aec, body_rva: 0x34a90, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x49a538, case_rva: 0x33af8, body_rva: 0x33b04, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x49ac88, case_rva: 0x33c07, body_rva: 0x33c0f, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x499ad0, case_rva: 0x33c7c, body_rva: 0x34973, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x49b708, case_rva: 0x33c88, body_rva: 0x3496b, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x49bf90, case_rva: 0x33c94, body_rva: 0x348e8, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x49c038, case_rva: 0x33ca0, body_rva: 0x348e8, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x499680, case_rva: 0x33cac, body_rva: 0x34841, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x498dc8, case_rva: 0x33cb8, body_rva: 0x34841, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x498ae0, case_rva: 0x33cc4, body_rva: 0x34849, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4992d8, case_rva: 0x33cd0, body_rva: 0x33a08, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4beb48, value: 0x0, site: 0x33a08 }, Op::Store { addr: 0xc4bdf7c, value: 0x0, site: 0x33a12 }, Op::Store { addr: 0xc4bdf80, value: 0x0, site: 0x33a1c }], open: None },
    Row { page_rva: 0x49a028, case_rva: 0x33cdc, body_rva: 0x33ce8, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x49c968, case_rva: 0x33e5e, body_rva: 0x33e6a, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x49c5d8, case_rva: 0x33ff4, body_rva: 0x34000, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x49d640, case_rva: 0x3406c, body_rva: 0x34078, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x49c128, case_rva: 0x34173, body_rva: 0x3417b, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x34180 }, Op::Call { target: 0x19da0, site: 0x3418a, ecx: Some(0xc4cf040), args: &[] }, Op::Store { addr: 0xc4cf040, value: 0x2, site: 0x34199 }, Op::Store { addr: 0xc4cf044, value: 0x1, site: 0x341a3 }, Op::Call { target: 0x3fac0, site: 0x341a9, ecx: Some(0xc4bc2e0), args: &[0xa9] }], open: None },
    Row { page_rva: 0x49c7d0, case_rva: 0x341b3, body_rva: 0x341bf, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x49d148, case_rva: 0x34240, body_rva: 0x3424c, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4a0778, case_rva: 0x3433f, body_rva: 0x3434b, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4a0e80, case_rva: 0x34429, body_rva: 0x3480e, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x49fb78, case_rva: 0x34435, body_rva: 0x3480e, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4a1768, case_rva: 0x34441, body_rva: 0x3480e, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4a1108, case_rva: 0x3444d, body_rva: 0x34459, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4a1930, case_rva: 0x344db, body_rva: 0x344e7, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4a0010, case_rva: 0x34609, body_rva: 0x34611, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x34611 }, Op::Store { addr: 0xc4bc2f0, value: 0xb, site: 0x34617 }, Op::Store { addr: 0xc4bc2f4, value: 0x4, site: 0x34621 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x35f10 }], open: None },
    Row { page_rva: 0x4a0328, case_rva: 0x34630, body_rva: 0x34638, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x34638 }, Op::Store { addr: 0xc4cf040, value: 0x9, site: 0x34642 }, Op::Store { addr: 0xc4cf044, value: 0x15, site: 0x3464c }], open: None },
    Row { page_rva: 0x49f200, case_rva: 0x3465b, body_rva: 0x347e9, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0x12, site: 0x347f0 }, Op::Store { addr: 0xc4bdf5c, value: 0x2, site: 0x347fa }, Op::Call { target: 0x45450, site: 0x34804, ecx: Some(0xc4bdf58), args: &[0x5] }], open: None },
    Row { page_rva: 0x49f950, case_rva: 0x34667, body_rva: 0x347e9, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0x12, site: 0x347f0 }, Op::Store { addr: 0xc4bdf5c, value: 0x2, site: 0x347fa }, Op::Call { target: 0x45450, site: 0x34804, ecx: Some(0xc4bdf58), args: &[0x5] }], open: None },
    Row { page_rva: 0x4a0490, case_rva: 0x34673, body_rva: 0x3467b, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bc2f0, value: 0x5, site: 0x3467b }, Op::Store { addr: 0xc4bc2f4, value: 0x4, site: 0x34685 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x35f10 }], open: None },
    Row { page_rva: 0x49e5a0, case_rva: 0x34694, body_rva: 0x3469c, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x11, site: 0x3469c }, Op::Store { addr: 0xc4be12c, value: 0x2, site: 0x346a6 }], open: None },
    Row { page_rva: 0x4a1270, case_rva: 0x346b5, body_rva: 0x346bd, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf6c, value: 0x11, site: 0x346bd }, Op::Store { addr: 0xc4bc340, value: 0x3, site: 0x346c7 }], open: None },
    Row { page_rva: 0x49ef30, case_rva: 0x346d6, body_rva: 0x346de, phase: Phase::Page, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x346e3 }, Op::Call { target: 0x19da0, site: 0x346ed, ecx: Some(0xc4cf040), args: &[] }, Op::Store { addr: 0xc4cf040, value: 0x14, site: 0x346f2 }, Op::Store { addr: 0xc4cf044, value: 0x14, site: 0x346fc }], open: None },
    Row { page_rva: 0x49de50, case_rva: 0x3470b, body_rva: 0x34737, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x49dbe0, case_rva: 0x34713, body_rva: 0x34737, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x49e078, case_rva: 0x3471b, body_rva: 0x34737, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x49d9e8, case_rva: 0x34723, body_rva: 0x34737, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x49e318, case_rva: 0x3472b, body_rva: 0x34737, phase: Phase::Page, ops: &[], open: Some(OpenKind::Guarded) },
    // -- phase2 --
    Row { page_rva: 0x48be98, case_rva: 0x35f1d, body_rva: 0x35f24, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48bdf0, case_rva: 0x35f4d, body_rva: 0x35f54, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bc3d8, value: 0x1, site: 0x35f54 }, Op::Store { addr: 0xc4bc3c4, value: 0x1, site: 0x35f5e }], open: None },
    Row { page_rva: 0x48bd30, case_rva: 0x35f6f, body_rva: 0x35f76, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48c258, case_rva: 0x35f9f, body_rva: 0x35faa, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48bd90, case_rva: 0x36014, body_rva: 0x3601f, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48bbb0, case_rva: 0x360af, body_rva: 0x360ba, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48c828, case_rva: 0x36117, body_rva: 0x36b3d, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48ca20, case_rva: 0x36122, body_rva: 0x36b36, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48c738, case_rva: 0x3612d, body_rva: 0x36b2f, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48c6c0, case_rva: 0x36138, body_rva: 0x36b28, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48cac8, case_rva: 0x36143, body_rva: 0x36b21, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48c918, case_rva: 0x3614e, body_rva: 0x36b1a, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48c648, case_rva: 0x36159, body_rva: 0x36b13, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48c9c0, case_rva: 0x36164, body_rva: 0x36b0c, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48c7c8, case_rva: 0x3616f, body_rva: 0x36b05, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48cb10, case_rva: 0x3617a, body_rva: 0x36afe, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48c5d0, case_rva: 0x36185, body_rva: 0x36af7, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48c888, case_rva: 0x36190, body_rva: 0x36aa8, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48c960, case_rva: 0x3619b, body_rva: 0x36a9e, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48ccd8, case_rva: 0x361a6, body_rva: 0x36a03, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48cc00, case_rva: 0x361b1, body_rva: 0x36a03, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48cd68, case_rva: 0x361bc, body_rva: 0x36a03, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48d050, case_rva: 0x361c7, body_rva: 0x36a03, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48d110, case_rva: 0x361d2, body_rva: 0x36a03, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48ce58, case_rva: 0x361dd, body_rva: 0x36a03, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48d1d0, case_rva: 0x361e8, body_rva: 0x36a03, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48cb70, case_rva: 0x361f3, body_rva: 0x36a03, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48ced0, case_rva: 0x361fe, body_rva: 0x36a03, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48cde0, case_rva: 0x36209, body_rva: 0x36a03, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48d170, case_rva: 0x36214, body_rva: 0x36a03, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48cf60, case_rva: 0x3621f, body_rva: 0x36a1c, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48cc60, case_rva: 0x3622a, body_rva: 0x36a1c, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48cfd8, case_rva: 0x36235, body_rva: 0x36a1c, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48d0b0, case_rva: 0x36240, body_rva: 0x36a79, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x36a79 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x36a83 }, Op::Store { addr: 0xc4bc2f0, value: 0x8, site: 0x36a8d }], open: None },
    Row { page_rva: 0x4854a8, case_rva: 0x3624b, body_rva: 0x36256, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x487908, case_rva: 0x36375, body_rva: 0x368f2, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x487c08, case_rva: 0x36380, body_rva: 0x368f2, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x485b50, case_rva: 0x3638b, body_rva: 0x368f2, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x486918, case_rva: 0x36396, body_rva: 0x368f2, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x486090, case_rva: 0x363a1, body_rva: 0x368f2, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4850e8, case_rva: 0x363ac, body_rva: 0x368f2, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x486498, case_rva: 0x363b7, body_rva: 0x368f2, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x487488, case_rva: 0x363c2, body_rva: 0x368f2, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x48efb8, case_rva: 0x363cd, body_rva: 0x36803, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4918c8, case_rva: 0x363d8, body_rva: 0x36803, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x491268, case_rva: 0x363e3, body_rva: 0x36803, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x493da0, case_rva: 0x363ee, body_rva: 0x36803, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x496758, case_rva: 0x363f9, body_rva: 0x36803, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x499398, case_rva: 0x36404, body_rva: 0x36803, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x49c218, case_rva: 0x3640f, body_rva: 0x36803, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4a2080, case_rva: 0x3641a, body_rva: 0x366f7, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4a2a58, case_rva: 0x36425, body_rva: 0x366f7, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4a2770, case_rva: 0x36430, body_rva: 0x366f7, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4a2548, case_rva: 0x3643b, body_rva: 0x366f7, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4a1e40, case_rva: 0x36446, body_rva: 0x366f7, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4a1db0, case_rva: 0x36451, body_rva: 0x36458, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x3645d }, Op::Call { target: 0x19da0, site: 0x36467, ecx: Some(0xc4cf040), args: &[] }, Op::Store { addr: 0xc4cf040, value: 0x11, site: 0x3646c }], open: None },
    Row { page_rva: 0x4a2038, case_rva: 0x3647d, body_rva: 0x36484, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4a2b30, case_rva: 0x364d1, body_rva: 0x364dc, phase: Phase::Tail, ops: &[], open: Some(OpenKind::Guarded) },
    Row { page_rva: 0x4a20f8, case_rva: 0x3658d, body_rva: 0x36594, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x36594 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x3659e }, Op::Store { addr: 0xc4bc2f0, value: 0x0, site: 0x365a8 }], open: None },
    Row { page_rva: 0x4a2920, case_rva: 0x365b9, body_rva: 0x366c8, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x366c8 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x366d2 }, Op::Store { addr: 0xc4bc2f0, value: 0xa, site: 0x366dc }, Op::Store { addr: 0xc4bc2f4, value: 0x1, site: 0x366e6 }], open: None },
    Row { page_rva: 0x4a24b8, case_rva: 0x365c4, body_rva: 0x366c8, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x366c8 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x366d2 }, Op::Store { addr: 0xc4bc2f0, value: 0xa, site: 0x366dc }, Op::Store { addr: 0xc4bc2f4, value: 0x1, site: 0x366e6 }], open: None },
    Row { page_rva: 0x4a2878, case_rva: 0x365cf, body_rva: 0x365d6, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x365db }, Op::Call { target: 0x19da0, site: 0x365e5, ecx: Some(0xc4cf040), args: &[] }, Op::Store { addr: 0xc4cf040, value: 0x12, site: 0x365ea }], open: None },
    Row { page_rva: 0x4a2848, case_rva: 0x365fb, body_rva: 0x36602, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x36607 }, Op::Call { target: 0x19da0, site: 0x36611, ecx: Some(0xc4cf040), args: &[] }, Op::Store { addr: 0xc4cf040, value: 0x6, site: 0x36616 }], open: None },
    Row { page_rva: 0x4a23b0, case_rva: 0x36627, body_rva: 0x36699, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x36699 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x366a3 }, Op::Store { addr: 0xc4bc2f0, value: 0xa, site: 0x366ad }, Op::Store { addr: 0xc4bc2f4, value: 0x3, site: 0x366b7 }], open: None },
    Row { page_rva: 0x4a2668, case_rva: 0x36632, body_rva: 0x36699, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf58, value: 0x1, site: 0x36699 }, Op::Store { addr: 0xc4bc2e4, value: 0x2, site: 0x366a3 }, Op::Store { addr: 0xc4bc2f0, value: 0xa, site: 0x366ad }, Op::Store { addr: 0xc4bc2f4, value: 0x3, site: 0x366b7 }], open: None },
    Row { page_rva: 0x4a29c8, case_rva: 0x3663d, body_rva: 0x36644, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x13, site: 0x36647 }, Op::Store { addr: 0xc4bbdf4, value: 0x0, site: 0x36658 }], open: None },
    Row { page_rva: 0x4a21e8, case_rva: 0x36669, body_rva: 0x36674, phase: Phase::Tail, ops: &[Op::Store { addr: 0xc4bdf5c, value: 0x12, site: 0x36674 }, Op::Store { addr: 0xc4cf040, value: 0x7, site: 0x3667e }, Op::Store { addr: 0xc4cf044, value: 0xa, site: 0x36688 }], open: None },
];

/// Look a dispatch key up in one phase (linear search over [`ROWS`]).
pub fn row(page_rva: u32, phase: Phase) -> Option<&'static Row> {
    ROWS.iter()
        .find(|row| row.page_rva == page_rva && row.phase == phase)
}
