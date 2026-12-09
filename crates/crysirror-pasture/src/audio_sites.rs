// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! Every static audio trigger site of the installed `game.exe` (probe §4.2).
//!
//! One row per direct `call` into the WAV loader at `0x6e60`: 186 calls, the
//! count `audio::TRIGGER_SITE_COUNT` carries. The rows are a read of the
//! profile executable's bytes (SHA-256 `9c5f86d6...4bd5da67`); the program is
//! never executed and no game data is stored here, only RVAs and their
//! argument provenance.
//!
//! ## Method
//!
//! 1. Parse the PE image and decode `.text` (RVA `0x1000`, 303,763 B) as 32-bit
//!    x86. A direct `call` whose target is `0x6e60` is a trigger site.
//! 2. A linear sweep finds 186 such calls. A recursive descent from the entry
//!    point, every direct-call target and every `push ebp; mov ebp, esp`
//!    prologue reaches the same 186 addresses, so the count is not a sweep
//!    artefact.
//! 3. Each site formats its own path: `push <id>`, `push <form>`,
//!    `push <buffer>`, `call <sprintf>`, then `push <out>`, `push <buffer>`,
//!    `call 0x6e60`, then the player `0x6fd0`. The three UTF-16LE forms decide
//!    the group: `0x50754` `sound\bgm\%d.wav`, `0x50778` `sound\se\%d.wav`
//!    and `0x50798` `sound\voice\%d.wav`.
//! 4. The instruction that pushes the `%d` decides [`TriggerSite::source`]. A
//!    `push imm` is the file number. A `push reg` is the file number when a
//!    `cmp reg, imm` and a guard jump past the call dominate the push, and is
//!    otherwise computed at run time. One call takes its `%d` from two paths.
//! 5. Every file number derived this way exists in the installation
//!    (`sound\bgm` 0..=12, `sound\se` 0..=25, `sound\voice` 0..=1289), which
//!    is the cross-check that the immediates are ids and not another argument.
//!
//! ## Blocks
//!
//! [`TriggerSite::block`] is the greatest start at or below the call, where the
//! start set is the entry point plus every direct-call target plus every
//! `push ebp; mov ebp, esp` prologue (246 starts, 42 of them own a site). A
//! block may hold more than one logical function: the program reaches bodies
//! through `call reg` and `call [mem]` as well (probe §5), so an indirect-only
//! body has no call target to start it. The `call` RVA is the precise datum;
//! the block groups sites that one start dominates, and it never invents a
//! boundary the bytes do not show.

use crate::audio::Group;
use ArgSource::{Guarded, Immediate, Register, Split};
use Group::{Bgm, Se, Voice};

/// How a site produces the `%d` of its `sound\<group>\%d.wav` form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArgSource {
    /// `push imm32`: the file number is in the site's own bytes.
    Immediate,
    /// `push reg`, with `cmp reg, imm` and a guard jump past the call, so the
    /// pushing path can only run with that one value.
    Guarded,
    /// `push reg` whose value the site computes: a roll, a state field or a
    /// voice id loaded from the character record. No file number is static.
    Register,
    /// One call fed by two paths that push different `%d` arguments.
    Split,
}

/// One registered trigger site.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TriggerSite {
    /// RVA of the `call` into the WAV loader (`0x6e60`).
    pub call: u32,
    /// Start of the block that contains the call ([`ArgSource`] rules above).
    pub block: u32,
    /// Group proven by the path form this site formats through.
    pub group: Group,
    /// Where the `%d` argument comes from.
    pub source: ArgSource,
    /// The file number, when the site's instructions prove one.
    pub index: Option<u32>,
}

impl TriggerSite {
    /// The file this site plays, when the derivation is static.
    pub fn dispatched(&self) -> Option<(Group, u32)> {
        self.index.map(|index| (self.group, index))
    }
}

const fn site(
    call: u32,
    block: u32,
    group: Group,
    source: ArgSource,
    index: Option<u32>,
) -> TriggerSite {
    TriggerSite {
        call,
        block,
        group,
        source,
        index,
    }
}

/// Every loader call, in ascending RVA order.
pub const TRIGGERS: [TriggerSite; crate::audio::TRIGGER_SITE_COUNT] = [
    // block 0x001240
    site(0x001731, 0x001240, Se, Register, None),
    site(0x001ac1, 0x001240, Voice, Register, None),
    site(0x001d2a, 0x001240, Se, Immediate, Some(1)),
    site(0x001e23, 0x001240, Se, Immediate, Some(1)),
    site(0x001ef6, 0x001240, Se, Immediate, Some(1)),
    site(0x00202a, 0x001240, Se, Immediate, Some(1)),
    site(0x002585, 0x001240, Se, Immediate, Some(2)),
    site(0x002b9c, 0x001240, Se, Immediate, Some(1)),
    site(0x002d6d, 0x001240, Se, Immediate, Some(19)),
    site(0x00320a, 0x001240, Se, Immediate, Some(19)),
    site(0x0032cd, 0x001240, Se, Immediate, Some(2)),
    site(0x0034b1, 0x001240, Se, Split, None),
    // block 0x007990
    site(0x007b3a, 0x007990, Bgm, Immediate, Some(1)),
    // block 0x008100
    site(0x0081da, 0x008100, Bgm, Immediate, Some(2)),
    site(0x008271, 0x008100, Bgm, Immediate, Some(5)),
    site(0x009924, 0x008100, Bgm, Immediate, Some(9)),
    site(0x009dc7, 0x008100, Se, Immediate, Some(9)),
    site(0x009ee2, 0x008100, Bgm, Immediate, Some(9)),
    // block 0x00a0c0
    site(0x00a9f2, 0x00a0c0, Se, Immediate, Some(1)),
    site(0x00aa8b, 0x00a0c0, Se, Immediate, Some(3)),
    // block 0x00c060
    site(0x00c11f, 0x00c060, Se, Immediate, Some(1)),
    site(0x00c1ab, 0x00c060, Se, Immediate, Some(1)),
    site(0x00c29b, 0x00c060, Se, Immediate, Some(1)),
    site(0x00c58d, 0x00c060, Se, Immediate, Some(1)),
    site(0x00c69b, 0x00c060, Se, Immediate, Some(1)),
    site(0x00c78d, 0x00c060, Se, Immediate, Some(1)),
    // block 0x00c940
    site(0x00c9ec, 0x00c940, Se, Immediate, Some(1)),
    site(0x00cba9, 0x00c940, Se, Immediate, Some(1)),
    site(0x00ce88, 0x00c940, Se, Immediate, Some(13)),
    site(0x00cf32, 0x00c940, Se, Immediate, Some(1)),
    // block 0x00d050
    site(0x00d0dd, 0x00d050, Se, Immediate, Some(9)),
    site(0x00d1e7, 0x00d050, Se, Immediate, Some(1)),
    // block 0x00d230
    site(0x00d38f, 0x00d230, Se, Immediate, Some(10)),
    site(0x00d423, 0x00d230, Se, Immediate, Some(1)),
    // block 0x00d480
    site(0x00d517, 0x00d480, Se, Immediate, Some(16)),
    site(0x00d768, 0x00d480, Se, Immediate, Some(1)),
    site(0x00d980, 0x00d480, Se, Immediate, Some(1)),
    site(0x00dabb, 0x00d480, Se, Immediate, Some(1)),
    site(0x00db84, 0x00d480, Se, Immediate, Some(1)),
    site(0x00dc57, 0x00d480, Se, Immediate, Some(1)),
    site(0x00dd7a, 0x00d480, Se, Immediate, Some(1)),
    site(0x00de6f, 0x00d480, Se, Immediate, Some(1)),
    site(0x00df91, 0x00d480, Se, Immediate, Some(1)),
    site(0x00e120, 0x00d480, Se, Immediate, Some(1)),
    site(0x00e281, 0x00d480, Se, Immediate, Some(1)),
    site(0x00e385, 0x00d480, Se, Immediate, Some(1)),
    site(0x00e4ee, 0x00d480, Se, Immediate, Some(15)),
    // block 0x0120a0
    site(0x012fe8, 0x0120a0, Se, Immediate, Some(1)),
    site(0x01309f, 0x0120a0, Se, Immediate, Some(1)),
    site(0x01318a, 0x0120a0, Se, Immediate, Some(1)),
    site(0x013210, 0x0120a0, Se, Immediate, Some(2)),
    // block 0x013d70
    site(0x013f8a, 0x013d70, Se, Immediate, Some(1)),
    site(0x0140bc, 0x013d70, Se, Immediate, Some(1)),
    site(0x014106, 0x013d70, Se, Immediate, Some(3)),
    site(0x0141d7, 0x013d70, Se, Immediate, Some(1)),
    site(0x0142e2, 0x013d70, Se, Immediate, Some(1)),
    site(0x014450, 0x013d70, Se, Immediate, Some(2)),
    // block 0x015280
    site(0x015320, 0x015280, Se, Immediate, Some(1)),
    site(0x015426, 0x015280, Se, Immediate, Some(1)),
    site(0x015509, 0x015280, Se, Immediate, Some(2)),
    site(0x01563e, 0x015280, Se, Register, None),
    site(0x0156d0, 0x015280, Se, Register, None),
    site(0x015764, 0x015280, Se, Immediate, Some(2)),
    // block 0x016380
    site(0x01647e, 0x016380, Se, Immediate, Some(1)),
    site(0x01682e, 0x016380, Se, Immediate, Some(3)),
    site(0x0168f1, 0x016380, Se, Immediate, Some(2)),
    // block 0x016a90
    site(0x01743c, 0x016a90, Se, Immediate, Some(1)),
    // block 0x018db0
    site(0x018ebc, 0x018db0, Se, Immediate, Some(1)),
    site(0x018f2c, 0x018db0, Se, Guarded, Some(1)),
    site(0x018fb2, 0x018db0, Se, Immediate, Some(1)),
    site(0x0190b3, 0x018db0, Se, Immediate, Some(1)),
    site(0x01913a, 0x018db0, Se, Immediate, Some(1)),
    site(0x0192a7, 0x018db0, Se, Immediate, Some(1)),
    site(0x01935c, 0x018db0, Se, Immediate, Some(1)),
    site(0x019481, 0x018db0, Se, Immediate, Some(2)),
    // block 0x01a2f0
    site(0x01a465, 0x01a2f0, Se, Immediate, Some(3)),
    site(0x01a4a0, 0x01a2f0, Se, Immediate, Some(1)),
    site(0x01a587, 0x01a2f0, Se, Immediate, Some(3)),
    site(0x01a5d1, 0x01a2f0, Se, Immediate, Some(1)),
    site(0x01a675, 0x01a2f0, Se, Immediate, Some(3)),
    // block 0x01b190
    site(0x01b3d5, 0x01b190, Se, Immediate, Some(1)),
    site(0x01b47c, 0x01b190, Se, Immediate, Some(1)),
    site(0x01b5be, 0x01b190, Se, Immediate, Some(1)),
    site(0x01b664, 0x01b190, Se, Immediate, Some(1)),
    site(0x01b7a7, 0x01b190, Se, Immediate, Some(3)),
    site(0x01b7d3, 0x01b190, Se, Immediate, Some(5)),
    site(0x01b98e, 0x01b190, Se, Immediate, Some(2)),
    site(0x01ba33, 0x01b190, Se, Immediate, Some(2)),
    // block 0x01baa0
    site(0x01d195, 0x01baa0, Se, Immediate, Some(1)),
    site(0x01d274, 0x01baa0, Se, Immediate, Some(1)),
    site(0x01d6cf, 0x01baa0, Se, Immediate, Some(2)),
    // block 0x01eb40
    site(0x01ec81, 0x01eb40, Voice, Register, None),
    // block 0x01f210
    site(0x01f6ea, 0x01f210, Se, Immediate, Some(9)),
    site(0x01f769, 0x01f210, Se, Immediate, Some(9)),
    site(0x01f842, 0x01f210, Se, Immediate, Some(3)),
    site(0x01f8de, 0x01f210, Se, Immediate, Some(2)),
    // block 0x020cb0
    site(0x020d49, 0x020cb0, Se, Immediate, Some(1)),
    site(0x02104d, 0x020cb0, Se, Immediate, Some(1)),
    site(0x02135e, 0x020cb0, Se, Immediate, Some(1)),
    // block 0x022b10
    site(0x022b89, 0x022b10, Se, Immediate, Some(17)),
    site(0x022c44, 0x022b10, Se, Immediate, Some(18)),
    site(0x022cff, 0x022b10, Se, Immediate, Some(3)),
    site(0x022fbb, 0x022b10, Se, Immediate, Some(1)),
    // block 0x023890
    site(0x023977, 0x023890, Se, Immediate, Some(1)),
    site(0x023a59, 0x023890, Se, Immediate, Some(1)),
    site(0x023d56, 0x023890, Se, Immediate, Some(1)),
    site(0x023dda, 0x023890, Se, Immediate, Some(2)),
    site(0x023f30, 0x023890, Se, Immediate, Some(1)),
    site(0x023f84, 0x023890, Se, Immediate, Some(1)),
    site(0x023fbe, 0x023890, Se, Immediate, Some(8)),
    site(0x023ffc, 0x023890, Se, Guarded, Some(1)),
    site(0x024101, 0x023890, Se, Immediate, Some(1)),
    site(0x02421b, 0x023890, Se, Immediate, Some(2)),
    // block 0x025b20
    site(0x025e57, 0x025b20, Bgm, Immediate, Some(2)),
    // block 0x026c00
    site(0x026f77, 0x026c00, Bgm, Immediate, Some(9)),
    site(0x02700d, 0x026c00, Bgm, Immediate, Some(9)),
    site(0x0270b6, 0x026c00, Bgm, Immediate, Some(9)),
    site(0x027221, 0x026c00, Bgm, Immediate, Some(5)),
    site(0x0272f0, 0x026c00, Bgm, Immediate, Some(5)),
    site(0x0273c2, 0x026c00, Bgm, Immediate, Some(6)),
    site(0x027497, 0x026c00, Bgm, Immediate, Some(8)),
    site(0x0276b1, 0x026c00, Bgm, Immediate, Some(9)),
    // block 0x027d70
    site(0x028278, 0x027d70, Se, Immediate, Some(6)),
    // block 0x029300
    site(0x029392, 0x029300, Se, Immediate, Some(11)),
    // block 0x0299c0
    site(0x029a49, 0x0299c0, Se, Immediate, Some(1)),
    site(0x029ce2, 0x0299c0, Se, Immediate, Some(1)),
    site(0x029db5, 0x0299c0, Se, Immediate, Some(1)),
    site(0x029e7b, 0x0299c0, Se, Immediate, Some(1)),
    site(0x029f47, 0x0299c0, Se, Immediate, Some(1)),
    site(0x02a045, 0x0299c0, Se, Immediate, Some(1)),
    site(0x02a088, 0x0299c0, Se, Immediate, Some(1)),
    // block 0x02a0d0
    site(0x02a180, 0x02a0d0, Se, Immediate, Some(1)),
    site(0x02a377, 0x02a0d0, Se, Immediate, Some(1)),
    // block 0x02a3f0
    site(0x02a50d, 0x02a3f0, Se, Immediate, Some(1)),
    site(0x02a60a, 0x02a3f0, Se, Immediate, Some(3)),
    site(0x02a652, 0x02a3f0, Se, Immediate, Some(3)),
    site(0x02a696, 0x02a3f0, Se, Immediate, Some(1)),
    site(0x02a7e3, 0x02a3f0, Bgm, Immediate, Some(7)),
    site(0x02af68, 0x02a3f0, Se, Immediate, Some(1)),
    // block 0x02b200
    site(0x02b49f, 0x02b200, Se, Immediate, Some(1)),
    site(0x02b628, 0x02b200, Se, Immediate, Some(12)),
    // block 0x02ec50
    site(0x02ed22, 0x02ec50, Se, Immediate, Some(1)),
    site(0x02ef10, 0x02ec50, Se, Immediate, Some(1)),
    site(0x02ef56, 0x02ec50, Se, Guarded, Some(1)),
    site(0x02ef9e, 0x02ec50, Voice, Immediate, Some(1)),
    site(0x02f175, 0x02ec50, Se, Guarded, Some(1)),
    site(0x02f1d7, 0x02ec50, Voice, Immediate, Some(1)),
    site(0x02f39e, 0x02ec50, Se, Immediate, Some(1)),
    site(0x02f4cc, 0x02ec50, Se, Immediate, Some(1)),
    site(0x02f5f1, 0x02ec50, Se, Immediate, Some(2)),
    site(0x02f656, 0x02ec50, Se, Immediate, Some(2)),
    // block 0x0315a0
    site(0x0315e9, 0x0315a0, Se, Immediate, Some(7)),
    site(0x03166d, 0x0315a0, Se, Immediate, Some(6)),
    site(0x031ce6, 0x0315a0, Se, Immediate, Some(15)),
    site(0x033ab6, 0x0315a0, Bgm, Immediate, Some(8)),
    site(0x036a6d, 0x0315a0, Bgm, Immediate, Some(10)),
    // block 0x036bd0
    site(0x037c26, 0x036bd0, Se, Immediate, Some(3)),
    site(0x037fb9, 0x036bd0, Se, Immediate, Some(25)),
    site(0x0380b6, 0x036bd0, Se, Immediate, Some(2)),
    site(0x0388f3, 0x036bd0, Se, Immediate, Some(3)),
    site(0x038d8d, 0x036bd0, Se, Immediate, Some(6)),
    site(0x038eca, 0x036bd0, Voice, Register, None),
    site(0x038fc4, 0x036bd0, Voice, Immediate, Some(123)),
    // block 0x039130
    site(0x039600, 0x039130, Se, Register, None),
    site(0x0399f3, 0x039130, Voice, Register, None),
    // block 0x039a20
    site(0x039e0d, 0x039a20, Se, Register, None),
    site(0x03a2cd, 0x039a20, Se, Immediate, Some(1)),
    site(0x03a469, 0x039a20, Se, Immediate, Some(1)),
    // block 0x03b120
    site(0x03b9fc, 0x03b120, Bgm, Immediate, Some(9)),
    // block 0x040ed0
    site(0x041048, 0x040ed0, Se, Immediate, Some(0)),
    site(0x04108e, 0x040ed0, Voice, Immediate, Some(0)),
    // block 0x041540
    site(0x04162b, 0x041540, Se, Immediate, Some(17)),
    site(0x0417db, 0x041540, Se, Immediate, Some(1)),
    site(0x041878, 0x041540, Se, Immediate, Some(2)),
    // block 0x043f00
    site(0x043fbf, 0x043f00, Se, Immediate, Some(1)),
    site(0x044243, 0x043f00, Se, Immediate, Some(2)),
    // block 0x045be0
    site(0x045ca9, 0x045be0, Se, Immediate, Some(1)),
    site(0x046222, 0x045be0, Se, Immediate, Some(8)),
    site(0x046378, 0x045be0, Se, Immediate, Some(8)),
    site(0x04687f, 0x045be0, Se, Immediate, Some(2)),
    // block 0x0468c0
    site(0x0469b0, 0x0468c0, Se, Immediate, Some(1)),
    site(0x046b5b, 0x0468c0, Bgm, Immediate, Some(5)),
    site(0x046bfd, 0x0468c0, Bgm, Immediate, Some(5)),
    site(0x047335, 0x0468c0, Se, Immediate, Some(1)),
    site(0x04748d, 0x0468c0, Se, Immediate, Some(1)),
    site(0x0475aa, 0x0468c0, Se, Immediate, Some(1)),
];

/// The row whose `call` is exactly `call`.
///
/// The table is sorted, so a miss is a site the profile does not have, not a
/// row this build forgot.
pub fn row(call: u32) -> Option<&'static TriggerSite> {
    TRIGGERS
        .binary_search_by_key(&call, |site| site.call)
        .ok()
        .map(|at| &TRIGGERS[at])
}

/// Sites whose file number is computed at run time, ascending by `call`.
pub fn open() -> impl Iterator<Item = &'static TriggerSite> {
    TRIGGERS.iter().filter(|site| site.index.is_none())
}
