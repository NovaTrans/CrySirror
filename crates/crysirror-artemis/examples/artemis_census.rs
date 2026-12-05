//! Read-only census of an installed Artemis pack and the boot-to-first-wait
//! probe.
//!
//! `ARTEMIS_CENSUS_GAME=<game root> cargo run --release -p crysirror-artemis \
//!     --example artemis_census`
//!
//! The directory is opened read-only: volumes are mounted by offset, payloads
//! are decrypted in memory and nothing is written beside the game data. Every
//! count comes from [`Census`], the same implementation `tests/bindings.rs`
//! exercises on synthetic scripts.
//!
//! The boot probe drives the real start-up stream through the machine. It stops
//! at the first `[wt]` and prints `boot_first_wait=<label>:<items>`; a stop at
//! an `Open` contract would print `boot_error` with the stop point as-is
//! instead of synthesising a wait.

use crysirror_artemis::bindings::Census;
use crysirror_artemis::host_map;
use crysirror_artemis::pfs;
use crysirror_artemis::vm::{Boot, Machine};
use crysirror_core::path::VfsPath;
use crysirror_core::service::{FileSystem, HostServices, InputFrame};
use crysirror_core::state::{ClientId, Command};
use crysirror_core::vm::VmYield;
use crysirror_resource::Archive;
use std::path::PathBuf;

/// Entry kinds whose decrypted payload starts with a signature the format
/// itself defines. The plaintext `.mp4` exception is deliberately absent: its
/// payload is not pad-obfuscated, so it proves nothing about the pad.
fn signature_matches(name: &str, bytes: &[u8]) -> bool {
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "jpg" | "jpeg" => bytes.starts_with(&[0xff, 0xd8, 0xff]),
        "ogg" | "ogv" => bytes.starts_with(b"OggS"),
        "psd" => bytes.starts_with(b"8BPS"),
        "wav" => bytes.starts_with(b"RIFF"),
        _ => false,
    }
}

/// Device-free host for the probe: no window, no audio device, no storage.
///
/// The probe only needs the clock; any capability a tag actually asks for
/// fails by name through the default `HostServices` refusals instead of being
/// invented here.
struct NoServices;

impl FileSystem for NoServices {
    fn read(&mut self, _: ClientId, _: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::Unsupported("census probe file read"))
    }
    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
}

impl HostServices for NoServices {
    fn submit(&mut self, _: ClientId, _: &[Command]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::Unsupported("census probe scene"))
    }
    fn now_ms(&self) -> u64 {
        0
    }
}

fn main() -> anyhow::Result<()> {
    let Some(root) = std::env::var_os("ARTEMIS_CENSUS_GAME").map(PathBuf::from) else {
        eprintln!(
            "ARTEMIS_CENSUS_GAME is not set: point it at the game root that holds root.pfs"
        );
        std::process::exit(2);
    };
    let pack = pfs::mount(&root)?;
    let names: Vec<&str> = pack.volume_names().collect();
    println!("volumes={}", names.len());
    println!("unique_names={}", pack.entries().len());
    println!(
        "overridden={}",
        pack.record_count().saturating_sub(pack.entries().len() as u64)
    );

    // Per volume: the first payload whose decrypted bytes carry the signature of
    // its own extension proves that volume's SHA-1(index) pad.
    let mut verified = 0usize;
    for volume in &names {
        let candidates: Vec<&str> = pack
            .entries()
            .iter()
            .filter(|entry| entry.metadata["volume"].as_str() == Some(volume))
            .map(|entry| entry.path.as_str())
            .collect();
        let mut proved = false;
        let mut tried = 0usize;
        for name in candidates {
            if tried >= 8 {
                break;
            }
            let extension_known = name.rsplit_once('.').is_some_and(|(_, extension)| {
                matches!(
                    extension.to_ascii_lowercase().as_str(),
                    "png" | "jpg" | "jpeg" | "ogg" | "ogv" | "psd" | "wav"
                )
            });
            if !extension_known {
                continue;
            }
            tried += 1;
            let bytes = pack.open(name)?;
            if signature_matches(name, &bytes) {
                proved = true;
                break;
            }
        }
        if proved {
            verified += 1;
        }
    }
    println!("pads_sha1_verified={verified}");

    let census = Census::run(&pack)?;
    println!("scripts={}", census.scripts);
    println!("asb_parsed={}", census.asb_parsed);
    println!("clua_used={}", census.clua_used.len());
    println!("clua_used_paren={}", census.clua_paren.len());
    println!(
        "clua_used_off_static_table={}",
        census.clua_used_off_static_table().len()
    );
    println!("tags_defined={}", census.tags_defined.len());
    println!("tags_called={}", census.tags_called.len());
    println!("ast_commands={}", census.ast_commands.len());
    println!("native_tags_used={}", census.native_tags_used().len());

    for name in &census.clua_used {
        println!("clua_method={name}");
    }
    for name in census.clua_used_off_static_table() {
        println!("clua_method_off_static_table={name}");
    }
    for name in &census.tags_defined {
        println!("tags_defined_name={name}");
    }
    for name in &census.tags_called {
        println!("tags_called_name={name}");
    }
    for (name, count) in &census.ast_commands {
        println!("ast_command={name}:{count}");
    }
    for name in census.native_tags_used() {
        println!("native_tag_used={name}");
    }
    for (extension, count) in &census.by_extension {
        println!("extension={extension}:{count}");
    }
    println!(
        "static_tables=clua:{} tags:{}",
        host_map::CLUA_METHODS.len(),
        host_map::NATIVE_TAGS.len()
    );

    let boot = Boot::read(&pack)?;
    println!(
        "canvas={}x{} fps={} boot={} savepath={}",
        boot.canvas[0], boot.canvas[1], boot.fps, boot.script, boot.save_path
    );
    let mut machine = Machine::boot(ClientId(1), pack)?;
    match machine.step(&mut NoServices, InputFrame::default(), 4096) {
        Ok(VmYield::WaitUntil(now)) => {
            let (label, items) = machine.position();
            println!("boot_first_wait={label}:{items} wait={now}ms");
            Ok(())
        }
        Ok(other) => {
            println!("boot_stop={other:?}");
            anyhow::bail!("the boot script did not reach a [wt] wait: {other:?}")
        }
        Err(error) => {
            println!("boot_error={error:#}");
            Err(error)
        }
    }
}
