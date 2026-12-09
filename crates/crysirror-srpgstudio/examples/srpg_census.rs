//! Read-only census of one retail copy, gated on `SRPG_CENSUS_GAME`.
//!
//! The game directory is supplied out of band: nothing under it is written, no
//! game data is copied into the repository, and the value is never printed.
//!
//! ```sh
//! SRPG_CENSUS_GAME=/path/to/game cargo run --release -p crysirror-srpgstudio \
//!     --example srpg_census
//! ```

use std::env;
use std::process::ExitCode;

use crysirror_srpgstudio::census::{GAME_DIR_ENV, census, require_game_dir};

fn main() -> ExitCode {
    let dir = match require_game_dir(env::var_os(GAME_DIR_ENV)) {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("{error:#}");
            return ExitCode::FAILURE;
        }
    };
    match census(&dir) {
        Ok(report) => {
            for line in report.lines() {
                println!("{line}");
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("census failed: {error:#}");
            ExitCode::FAILURE
        }
    }
}
