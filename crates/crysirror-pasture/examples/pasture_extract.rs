//! Summarise the user's installed `Prison` title archive without printing game text.
//!
//! Reads the installation named by the `PRISON_GAME_DIR` environment variable,
//! requires the digest to select the implemented title archive, rebuilds the
//! text table, decodes every `.tad` container and parses `system\system.dat`,
//! then prints `key=value` counts.
//! Nothing is written to the game directory, no segment content leaves the
//! process and every derived value stays on stdout.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use crysirror_pasture::{
    data::{self, SystemTable},
    image::decode_tad,
    text::{FormatKind, exe_sha256, require_game_dir, scan_pool, verify_pool_identity},
};

/// Directories one `pic` walk visits, so a pathological tree cannot spin.
const DIRECTORY_BUDGET: usize = 256;
/// `.tad` files one run decodes; the measured tree holds 210.
const CONTAINER_BUDGET: usize = 1024;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("pasture_extract: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let game_dir = require_game_dir(env::var_os("PRISON_GAME_DIR"))?;
    let exe_path = game_dir.join("game.exe");
    let exe_bytes = fs::read(&exe_path).with_context(|| format!("read {}", exe_path.display()))?;

    let digest = exe_sha256(&exe_bytes);
    verify_pool_identity(&exe_bytes)?;
    let table = scan_pool(&exe_bytes)?;

    let containers = tad_files(&game_dir.join("pic"))?;
    let mut segments = 0usize;
    for path in &containers {
        let bytes =
            fs::read(path).with_context(|| format!("read {}", path.display()))?;
        let atlas = decode_tad(&bytes).with_context(|| format!("decode {}", path.display()))?;
        segments += atlas.segments.len();
    }

    let system_path = game_dir.join("system").join("system.dat");
    let system_bytes =
        fs::read(&system_path).with_context(|| format!("read {}", system_path.display()))?;
    let system = SystemTable::parse(&system_bytes)?;

    println!("exe_sha256={digest}");
    println!("segments={}", table.len());
    println!("kana_segments={}", table.kana_segments());
    println!("format_s={}", table.format_segments(FormatKind::S));
    println!("format_d={}", table.format_segments(FormatKind::D));
    println!("pool_segments={}", table.len());
    println!("pool_chars={}", table.total_chars());
    println!("tad_files={}", containers.len());
    println!("tad_segments={segments}");
    println!("system_slots={}", data::SLOT_COUNT);
    // The parsed blob is the evidence: a table that could not reproduce its own
    // bytes is not a faithful read of the installed file.
    assert_eq!(
        system.bytes(),
        system_bytes,
        "system.dat did not round-trip its own bytes"
    );
    Ok(())
}

/// Every `.tad` container under `root`, in a stable order.
///
/// The picture tree is loose files in subdirectories (`bg`, `icon`, `menu`, …),
/// so the walk is recursive; both budgets fail by name instead of silently
/// truncating the census.
fn tad_files(root: &Path) -> Result<Vec<PathBuf>> {
    if !root.is_dir() {
        bail!("{} is not a directory", root.display());
    }
    let mut files = Vec::new();
    let mut directories = 0usize;
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        directories += 1;
        if directories > DIRECTORY_BUDGET {
            bail!("picture tree exceeds {DIRECTORY_BUDGET} directories");
        }
        let mut entries: Vec<PathBuf> = fs::read_dir(&directory)
            .with_context(|| format!("read {}", directory.display()))?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .collect();
        entries.sort();
        for entry in entries {
            if entry.is_dir() {
                pending.push(entry);
                continue;
            }
            let is_tad = entry
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("tad"));
            if is_tad {
                files.push(entry);
                if files.len() > CONTAINER_BUDGET {
                    bail!("picture tree exceeds {CONTAINER_BUDGET} .tad containers");
                }
            }
        }
    }
    files.sort();
    Ok(files)
}
