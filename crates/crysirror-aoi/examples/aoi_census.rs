//! Read-only census of a real Aoi game directory.
//!
//! The directory is never guessed: `AOI_CENSUS_GAME` must name the game root,
//! otherwise this exits non-zero with a message that names the variable. The
//! tool only reads files and prints `key=value` lines.

use std::path::Path;

use crysirror_aoi::census::{census, require_game_dir};

fn main() -> anyhow::Result<()> {
    let dir = require_game_dir(std::env::var_os("AOI_CENSUS_GAME"))?;
    let census = census(Path::new(&dir))?;
    print!("{census}");
    Ok(())
}
