//! Summarise the user's installed Prison build without printing game text.
//!
//! Reads `game.exe` from the directory named by the `PRISON_GAME_DIR`
//! environment variable, verifies the profile digest, rebuilds the text table
//! and prints `key=value` counts. Nothing is written to the game directory and
//! no segment content leaves the process.

use std::env;
use std::fs;
use std::process::ExitCode;

use anyhow::{Context, Result};
use crysirror_prison::text::{
    FormatKind, exe_sha256, require_game_dir, scan_pool, verify_pool_identity,
};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("prison_extract: {error:#}");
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

    println!("exe_sha256={digest}");
    println!("segments={}", table.len());
    println!("kana_segments={}", table.kana_segments());
    println!("format_s={}", table.format_segments(FormatKind::S));
    println!("format_d={}", table.format_segments(FormatKind::D));
    println!("pool_segments={}", table.len());
    println!("pool_chars={}", table.total_chars());
    Ok(())
}
