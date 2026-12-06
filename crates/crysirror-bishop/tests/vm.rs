// SPDX-License-Identifier: MIT
//! Synthetic fixtures for the Bishop start-up sequence and the BSXScript
//! record machine.
//!
//! Everything here is built by the test: a one-entry `embed.bsa` carrying a
//! `boot.lua` whose shape mirrors the shipped one (`math.randomseed`, the key
//! constants, `split`, `CommonData`/`PrivateData`), and a `BSXScript 3.3`
//! container whose payload is a record stream. No game data is stored in the
//! repository, and the retail `data/` is never read.
//!
//! Section one (`bishop_boot_lua_runs_on_shared_lua_vm`) also drives the record
//! machine: after the boot script completes, the packed records reach the
//! machine and fail by name with their program counter.

use crysirror_bishop::script::{CODE_CHUNK, PROFILE, open_script_pack};
use crysirror_bishop::vm::{
    BOOT_ARCHIVE, BOOT_SCRIPT, CANVAS, Config, DIALECT, Machine, SCRIPT_PACK,
};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{FileSystem, HostServices, InputFrame};
use crysirror_core::state::{ClientId, Command};
use crysirror_core::vm::VmYield;
use crysirror_lua::{Dialect, Lua, Value};

const CLIENT: ClientId = ClientId(11);
const NOW: u64 = 7_000;
/// Census record length: 0xC header plus three 0x14-byte slots (E21-7).
const RECORD_LEN: usize = 0x48;

// ---- synthetic boot volume -------------------------------------------------

/// A version 3 `BSA`: 16-byte header, data area, index at the tail, then the
/// name area the index refers to (`ArcBSA.cs`, and `tests/archive.rs`).
fn build_bsa(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let count = entries.len();
    let index_size = count * 12;
    let mut data = Vec::new();
    let mut offsets = Vec::with_capacity(count);
    for (_, body) in entries {
        offsets.push(16 + data.len() as u32);
        data.extend_from_slice(body);
    }
    let index_offset = (16 + data.len()) as u32;
    let names_base = index_offset as usize + index_size;
    let mut names = Vec::new();
    let mut records = Vec::with_capacity(index_size);
    for ((name, body), offset) in entries.iter().zip(&offsets) {
        records.extend_from_slice(&(names.len() as i32).to_le_bytes());
        records.extend_from_slice(&offset.to_le_bytes());
        records.extend_from_slice(&(body.len() as u32).to_le_bytes());
        names.extend_from_slice(name.as_bytes());
        names.push(0);
    }
    let mut volume = Vec::with_capacity(names_base + names.len());
    volume.extend_from_slice(b"BSA");
    volume.push(b'r');
    volume.extend_from_slice(b"c\0");
    volume.extend_from_slice(&[0, 0]);
    volume.extend_from_slice(&3i16.to_le_bytes());
    volume.extend_from_slice(&(count as i16).to_le_bytes());
    volume.extend_from_slice(&index_offset.to_le_bytes());
    volume.extend_from_slice(&data);
    volume.extend_from_slice(&records);
    volume.extend_from_slice(&names);
    volume
}

// ---- synthetic script pack -------------------------------------------------

fn put(value: u32, out: &mut [u8], at: usize) {
    out[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// A `BSXScript 3.3` container: magic, the table header, the two directory
/// tables ending at 0xA8, then the stream at 0x400.
///
/// Pair 0 carries the stream end and the record count, exactly as the sample
/// records it (`0x169369 = 0x400 + 1,478,505`, count 37,086). The remaining
/// pairs are not decoded by `open_script_pack` and stay zero here.
fn build_pack(version: &[u8], code: &[u8]) -> Vec<u8> {
    let payload_start = 0x400usize;
    let directory_end = 0xA8usize;
    let mut out = vec![0u8; payload_start];
    out[..10].copy_from_slice(b"BSXScript ");
    out[10..10 + version.len()].copy_from_slice(version);
    put(payload_start as u32, &mut out, 0x10);
    put(3, &mut out, 0x14);
    put(0x56, &mut out, 0x18);
    put(1, &mut out, 0x1C);
    put(directory_end as u32, &mut out, 0x20);
    put(0, &mut out, 0x24);
    put(0xA, &mut out, 0x28);
    put(0x100, &mut out, 0x2C);
    put((payload_start + code.len()) as u32, &mut out, 0x30);
    put((code.len() / RECORD_LEN) as u32, &mut out, 0x34);
    out.extend_from_slice(code);
    out
}

/// One record in the census form: `op` @0, `target` @4, `args` @8, then three
/// slots whose `kind` defaults to a continuation marker (0x8F) with width 32.
fn record(op: u32, target: u32, args: u32) -> Vec<u8> {
    let mut bytes = vec![0u8; RECORD_LEN];
    put(op, &mut bytes, 0x00);
    put(target, &mut bytes, 0x04);
    put(args, &mut bytes, 0x08);
    for slot in 0..3 {
        let at = 0x0C + slot * 0x14;
        put(0x8F, &mut bytes, at);
        bytes[at + 0x0D] = 32;
    }
    bytes
}

// ---- recording host --------------------------------------------------------

struct FixtureHost {
    assets: Vec<(String, Vec<u8>)>,
    now: u64,
}

impl FixtureHost {
    fn new(assets: &[(&str, Vec<u8>)]) -> Self {
        Self {
            assets: assets
                .iter()
                .map(|(name, bytes)| ((*name).to_string(), bytes.clone()))
                .collect(),
            now: NOW,
        }
    }
}

impl FileSystem for FixtureHost {
    fn read(&mut self, client: ClientId, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        assert_eq!(client, CLIENT);
        assert_eq!(path.mount(), Mount::Asset);
        self.assets
            .iter()
            .find(|(name, _)| name == path.relative())
            .map(|(_, bytes)| bytes.clone())
            .ok_or(crysirror_core::Error::NotFound)
    }

    fn write_atomic(
        &mut self,
        _: ClientId,
        _: &VfsPath,
        _: &[u8],
    ) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
}

impl HostServices for FixtureHost {
    fn submit(&mut self, _: ClientId, _: &[Command]) -> crysirror_core::Result<()> {
        Ok(())
    }

    fn now_ms(&self) -> u64 {
        self.now
    }
}

fn config() -> Config {
    Config {
        archives: vec![BOOT_ARCHIVE.to_string()],
        canvas: CANVAS,
    }
}

/// A machine whose boot volume carries `boot` and whose pack carries `code`.
fn machine_with(boot: &str, code: &[u8]) -> (Machine, FixtureHost) {
    machine_with_pack(boot, build_pack(b"3.3", code))
}

fn machine_with_pack(boot: &str, pack: Vec<u8>) -> (Machine, FixtureHost) {
    let host = FixtureHost::new(&[
        (
            BOOT_ARCHIVE,
            build_bsa(&[(BOOT_SCRIPT, boot.as_bytes())]),
        ),
        (SCRIPT_PACK, pack),
    ]);
    let machine = Machine::new(CLIENT, config()).expect("synthetic config validates");
    (machine, host)
}

/// The shipped `boot.lua` shape: random seed, key constants, `split`, the two
/// save tables, plus observations this suite pins.
const BOOT: &str = r#"
math.randomseed( 0 );
KEY_A	= 0x41;
KEY_B	= 0x42;
function split( s, delim )
	delim	= delim or ",";
	if string.find( s, delim ) == nil then
		return { s };
	end
	local	result	= {};
	local	pattern	= "(.-)" .. delim .. "()";
	local	last;
	for token, pos in string.gmatch( s, pattern ) do
		result[#result + 1]	= token;
		last	= pos;
	end
	result[#result + 1]	= string.sub( s, last );
	return result;
end
CommonData	= CommonData or {};
PrivateData	= PrivateData or {};
boot_seen	= "shared-lua";
boot_tokens	= #split( "a,b,c" );
boot_number	= math.type( 1 );
"#;

fn error_text(error: &anyhow::Error) -> String {
    format!("{error:#}")
}

/// The dialect control needs a host that never runs: a pure Lua chunk reaches
/// no binding.
struct Silent;

impl crysirror_lua::Host for Silent {
    fn call(
        &mut self,
        _: &mut Lua,
        id: u32,
        _: Vec<Value>,
    ) -> anyhow::Result<Vec<Value>> {
        panic!("the dialect control calls no host binding, got id {id}")
    }
}

// ---- the five frozen anchors ----------------------------------------------

/// The boot script runs on the shared Lua VM in the profile dialect, then the
/// packed records reach the BSXScript machine and fail with their pc.
#[test]
fn bishop_boot_lua_runs_on_shared_lua_vm() {
    // One record in the engine's dispatch census (0x5B is in no table) is
    // enough to prove the machine reads the pack: it must name the opcode and
    // the program counter, never decode it as something else.
    // The fixture hands the test the concrete machine the adapter boots, not a
    // test double: the annotation is the check.
    let (mut machine, mut host): (Machine, FixtureHost) = machine_with(BOOT, &record(0x5B, 0, 0));
    let yielded = machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("the synthetic boot script runs on the shared VM");
    assert!(
        matches!(yielded, VmYield::WaitUntil(deadline) if deadline == NOW + 16),
        "the boot tick yields one frame boundary, got {yielded:?}"
    );
    assert!(machine.boot_chain().is_empty(), "the fixture loads no unit");
    // Globals the script defines are visible to the host: this is a Lua VM, not
    // a reimplementation, and the real `split` body works unchanged.
    assert!(machine.global("boot_seen").raw_eq(&Value::str("shared-lua")));
    assert!(machine.global("boot_tokens").raw_eq(&Value::Int(3)));
    assert!(matches!(machine.global("split"), Value::Function(_)));
    assert!(matches!(machine.global("CommonData"), Value::Table(_)));
    assert!(machine.global("KEY_A").raw_eq(&Value::Int(0x41)));

    // The scene stream then fails by name with its pc.
    let error = machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect_err("an opcode outside every census table is never executed");
    let text = error_text(&error);
    assert!(text.contains("pc 0x0"), "{text}");
    assert!(text.contains("0x5b"), "{text}");
    assert_eq!(machine.pc(), 0, "a refused record does not advance the pc");

    // The census native-call form names its target instead.
    let (mut machine, mut host) = machine_with(BOOT, &record(0x231, 0x7D98A8, 0x10));
    machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("boot");
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 4_096)
            .expect_err("an unbound native call is refused"),
    );
    assert!(text.contains("pc 0x0"), "{text}");
    assert!(text.contains("native call 0x007d98a8"), "{text}");
}

/// An exhausted instruction budget is a yield, not an error: the host keeps the
/// tick and decides when to resume.
#[test]
fn bishop_budget_exhaustion_yields() {
    let (mut machine, mut host) = machine_with("while true do end\n", &[]);
    let yielded = machine
        .step(&mut host, InputFrame::default(), 200)
        .expect("budget exhaustion is reported as a yield");
    assert_eq!(yielded, VmYield::BudgetExhausted);
    assert!(!machine.halted());
    assert_eq!(machine.pc(), 0, "the scene stream was never admitted");
    // Deterministic: the same allowance reports the same yield again.
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 200)
            .expect("repeat"),
        VmYield::BudgetExhausted
    );
}

/// The dialect comes from the profile constant, and that constant has an
/// observable effect: Lua 5.3 compiles `1` as an integer, Lua 5.1 as a float.
#[test]
fn bishop_dialect_comes_from_profile_constant() {
    assert_eq!(DIALECT, Dialect::Lua51);
    let (mut machine, mut host) = machine_with(BOOT, &[]);
    machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("boot");
    assert_eq!(machine.dialect(), DIALECT);
    assert!(
        machine.global("boot_number").raw_eq(&Value::str("float")),
        "a Lua 5.1 literal is a float, got {:?}",
        machine.global("boot_number")
    );
    // Control: the same source under the default 5.3 dialect reports an integer,
    // so the observation above really distinguishes the two.
    let mut lua53 = Lua::with_dialect(Dialect::Lua53);
    let chunk = lua53
        .compile(b"return math.type( 1 )", "dialect control")
        .expect("control chunk compiles");
    let values = lua53
        .call(&chunk, Vec::new(), &mut Silent)
        .expect("control chunk runs");
    assert!(values[0].raw_eq(&Value::str("integer")));
}

/// Two boots of the same inputs reach the same state: nothing runs in
/// `Machine::new`, so a reboot cannot inherit a previous run.
#[test]
fn bishop_machine_reboot_reaches_same_boot_state() {
    let (mut first, mut first_host) = machine_with(BOOT, &[]);
    let (mut second, mut second_host) = machine_with(BOOT, &[]);
    let before = (first.dialect(), first.boot_chain().to_vec(), first.pc(), first.halted());
    assert_eq!(first.pc(), 0);
    let first_yield = first
        .step(&mut first_host, InputFrame::default(), 4_096)
        .expect("first boot");
    let second_yield = second
        .step(&mut second_host, InputFrame::default(), 4_096)
        .expect("second boot");
    assert_eq!(first_yield, second_yield);
    for name in ["boot_seen", "boot_tokens", "boot_number", "KEY_A"] {
        assert!(
            first.global(name).raw_eq(&second.global(name)),
            "global {name} differs across boots"
        );
    }
    assert_eq!(first.boot_chain(), second.boot_chain());
    assert_eq!(first.pc(), second.pc());
    assert_eq!(first.halted(), second.halted());
    // The reboot started clean: a fresh machine before its first step carries
    // no boot state at all.
    let (fresh, _host) = machine_with(BOOT, &[]);
    assert_eq!(
        (fresh.dialect(), fresh.boot_chain().to_vec(), fresh.pc(), fresh.halted()),
        before
    );
    // With no records the scene stream reports the end of the script.
    let ended = first
        .step(&mut first_host, InputFrame::default(), 4_096)
        .expect("an empty scene stream ends the script");
    assert_eq!(ended, VmYield::Halted);
}

/// Only `bishop-bsx-3.3` opens; every other container fails by name, both at the
/// container entry point and through a machine boot.
#[test]
fn bishop_unsupported_bsx_profile_fails() {
    let pack = open_script_pack(&build_pack(b"3.3", &[])).expect("the supported profile opens");
    assert_eq!(pack.profile, PROFILE);
    assert_eq!(pack.chunk(CODE_CHUNK), Some(&[][..]));

    let error = open_script_pack(&build_pack(b"3.2", &[]))
        .expect_err("an unclassified BSXScript version is refused");
    let text = error_text(&error);
    assert!(text.contains("unsupported BSXScript profile 3.2"), "{text}");

    let error = open_script_pack(b"BSA-not-a-script-pack")
        .expect_err("a foreign container is refused");
    assert!(
        error_text(&error).contains("BSXScript signature mismatch"),
        "{error:#}"
    );

    let (mut machine, mut host) = machine_with_pack(BOOT, build_pack(b"3.2", &[]));
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 4_096)
            .expect_err("the machine refuses a 3.2 pack"),
    );
    assert!(text.contains("unsupported BSXScript profile 3.2"), "{text}");
    assert!(text.contains(SCRIPT_PACK), "{text}");
}
