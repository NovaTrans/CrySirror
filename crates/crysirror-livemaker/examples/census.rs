// SPDX-License-Identifier: MPL-2.0
//! Read-only census of a LiveMaker installation: archive entries, chart
//! versions, command/function/event/property use, against this crate's
//! implementation status. Nothing is executed or written.
//!
//! `cargo run --release -p crysirror-livemaker --example census -- <game.exe|.dat> [--dump page.lsb]`
use anyhow::{Context, Result};
use crysirror_core::{service::AssetReader, state::ClientId};
use crysirror_livemaker::expr::{Func, FuncStatus};
use crysirror_livemaker::lsb::{Args, Expr, Kind, Script};
use crysirror_livemaker::tpword::Wd;
use crysirror_resource::{ArchiveFormat, DecodeContext, read_all};
use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex};

struct File(Mutex<std::fs::File>);
impl AssetReader for File {
    fn len(&self) -> crysirror_core::Result<u64> {
        Ok(self.0.lock().unwrap().metadata().map_err(|e| crysirror_core::Error::Io(e.to_string()))?.len())
    }
    fn read_at(&self, at: u64, out: &mut [u8]) -> crysirror_core::Result<usize> {
        let mut f = self.0.lock().unwrap();
        f.seek(SeekFrom::Start(at)).and_then(|_| f.read(out)).map_err(|e| crysirror_core::Error::Io(e.to_string()))
    }
}

fn funcs(e: &Expr, out: &mut BTreeMap<String, usize>) {
    for d in &e.entries {
        if let Some(f) = d.func {
            let name = Func::from_u8(f).map(|f| format!("{} [{:?}]", f.name(), f.status())).unwrap_or(format!("?{f:#x}"));
            *out.entry(name).or_default() += 1;
        }
    }
}



fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let path = args.get(1).context("usage: census <archive> [--dump page] [--extract name out]")?;
    let source: Arc<dyn AssetReader> = Arc::new(File(Mutex::new(std::fs::File::open(path)?)));
    let mut cx = DecodeContext::new(ClientId(1));
    cx.limits.max_entries = 1_000_000;
    cx.limits.max_index_size = 256 << 20;
    cx.limits.max_entry_size = 512 << 20;
    cx.limits.max_resident_bytes = 1 << 30;
    cx.source_name = Some(path.rsplit('/').next().unwrap().to_owned());
    let archive = crysirror_formats_arc::livemaker::Vf.open(source, &cx)?;
    let mut by_ext: BTreeMap<String, (usize, u64)> = BTreeMap::new();
    for e in archive.entries() {
        let ext = e.path.rsplit_once('.').map(|(_, x)| x.to_ascii_lowercase()).unwrap_or_default();
        let slot = by_ext.entry(ext).or_default();
        slot.0 += 1;
        slot.1 += e.stored_size;
    }
    println!("entries {}: {by_ext:?}", archive.entries().len());
    if let Some(i) = args.iter().position(|a| a == "--extract") {
        let (name, out) = (&args[i + 1], &args[i + 2]);
        let e = archive.entries().iter().find(|e| e.path.eq_ignore_ascii_case(name)).context("entry")?;
        let bytes = read_all(archive.open(e.id, &cx)?.as_ref(), 512 << 20)?;
        std::fs::write(out, bytes)?;
        return Ok(());
    }
    if let Some(i) = args.iter().position(|a| a == "--cinema") {
        let filter = args[i + 1].to_ascii_lowercase();
        for e in archive.entries().iter().filter(|e| e.path.to_ascii_lowercase().contains(&filter)) {
            let bytes = read_all(archive.open(e.id, &cx)?.as_ref(), 64 << 20)?;
            match crysirror_livemaker::lcm::parse(&bytes, "") {
                Ok(c) => {
                    println!("{} v{} size {:?} length {} tracks {}", e.path, c.version, c.size, c.length(), c.tracks.len());
                    for t in &c.tracks {
                        println!("  {:?}", t);
                    }
                }
                Err(err) => println!("{}: {err:#}", e.path),
            }
        }
        return Ok(());
    }
    if let Some(i) = args.iter().position(|a| a == "--extract-ext") {
        let (ext, out) = (args[i + 1].to_ascii_lowercase(), std::path::Path::new(&args[i + 2]));
        for e in archive.entries().iter().filter(|e| e.path.to_ascii_lowercase().ends_with(&ext)) {
            let target = out.join(e.path.replace(['\\', '/'], "_"));
            std::fs::write(target, read_all(archive.open(e.id, &cx)?.as_ref(), 512 << 20)?)?;
        }
        return Ok(());
    }
    if let Some(i) = args.iter().position(|a| a == "--list") {
        let filter = args.get(i + 1).map(|s| s.to_ascii_lowercase()).unwrap_or_default();
        for e in archive.entries().iter().filter(|e| e.path.to_ascii_lowercase().contains(&filter)) {
            println!("{:>10} {} {}", e.stored_size, e.metadata["storage"].as_str().unwrap_or(""), e.path);
        }
        return Ok(());
    }
    if let Some(e) = archive.entries().iter().find(|e| e.path.to_ascii_lowercase().ends_with(".lpb")) {
        let bytes = read_all(archive.open(e.id, &cx)?.as_ref(), 1 << 20)?;
        let p = crysirror_livemaker::lsb::Project::parse(&bytes)?;
        println!("project {:?} init={} exit={:?} settings={:?}", p.name, p.init_lsb, p.exit_lsb, p.system_settings);
    }
    let dump = args.iter().position(|a| a == "--dump").map(|i| args[i + 1].to_ascii_lowercase());
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut fns: BTreeMap<String, usize> = BTreeMap::new();
    let mut events: BTreeMap<String, usize> = BTreeMap::new();
    let mut props: BTreeMap<String, usize> = BTreeMap::new();
    let mut versions: BTreeMap<u32, usize> = BTreeMap::new();
    let mut tp_versions: BTreeMap<u32, usize> = BTreeMap::new();
    let mut failures = Vec::new();
    for e in archive.entries().iter().filter(|e| e.path.to_ascii_lowercase().ends_with(".lsb")) {
        let bytes = read_all(archive.open(e.id, &cx)?.as_ref(), 512 << 20)?;
        let script = match Script::parse(&bytes) {
            Ok(s) => s,
            Err(err) => {
                failures.push(format!("{}: {err:#}", e.path));
                continue;
            }
        };
        *versions.entry(script.version).or_default() += 1;
        if dump.as_deref() == Some(&e.path.to_ascii_lowercase()) {
            for (i, c) in script.commands.iter().enumerate() {
                let mut line = String::new();
                match &c.args {
                    Args::Component(list) => {
                        for (p, e) in list.iter().filter(|(_, e)| !e.is_empty()) {
                            line += &format!(" {}={}", crysirror_livemaker::props::name0(*p), e);
                        }
                    }
                    Args::TextIns { text, target, .. } => {
                        line = format!(" target={target} text={:?}", text.body.iter().map(|w| match w {
                            Wd::Char { ch, .. } => ch.to_string(),
                            Wd::Event { event, .. } => format!("{{{}}}", event.replace('\u{1}', "!").replace("\r\n", "|")),
                            Wd::Return { break_type, .. } => format!("<R{break_type}>"),
                            other => format!("<{other:?}>"),
                        }).collect::<String>());
                    }
                    other => {
                        line = match other {
                            Args::Name(n) => format!(" {n}"),
                            Args::Jump { page, .. } | Args::Call { page, .. } | Args::PcReset { page, .. } => format!(" -> {}:{}", page.page, page.label),
                            Args::VarNew { name, ty, scope, .. } => format!(" {name} type={ty} scope={scope}"),
                            Args::VarDel { name } => format!(" {name}"),
                            Args::GetProp { var, .. } => format!(" -> {var}"),
                            Args::Call { result, .. } if !result.is_empty() => format!(" result={result}"),
                            Args::While { end, .. } | Args::Break { end, .. } => format!(" end={end}"),
                            Args::WhileLoop { start, .. } | Args::Continue { start, .. } => format!(" start={start}"),
                            Args::GameSave { page, label, .. } => format!(" page={page} label={label:?}"),
                            _ => String::new(),
                        };
                        if let Args::Call { result, .. } = other {
                            if !result.is_empty() {
                                line += &format!(" result={result}");
                            }
                        }
                        for e in other.expressions() {
                            line += &format!(" | {e}");
                        }
                    }
                }
                println!("{i:5} {}{}{}", "  ".repeat(c.indent as usize), c.kind.name(), line);
                if args.iter().any(|a| a == "--raw") {
                    println!("        {:?}", c.args);
                }
            }
        }
        for c in &script.commands {
            *kinds.entry(c.kind.name().to_owned()).or_default() += 1;
            if let Args::Flip { wipe, source, .. } = &c.args {
                *kinds.entry(format!("Flip wipe={wipe}")).or_default() += 1;
                if let Some(src) = source.as_ref().filter(|e| !e.is_empty()) {
                    *kinds.entry(format!("Flip source={src}")).or_default() += 1;
                }
            }
            if let Args::TextIns { text, .. } = &c.args {
                for wd in &text.body {
                    if let Wd::Return { break_type, .. } = wd {
                        *kinds.entry(format!("TextIns break={break_type}")).or_default() += 1;
                    }
                }
            }
            if let Args::VarNew { scope, ty, .. } = &c.args {
                *kinds.entry(format!("VarNew scope={scope} type={ty}")).or_default() += 1;
            }
            for x in c.args.expressions() {
                funcs(x, &mut fns);
            }
            if let Args::Component(list) = &c.args {
                for (p, _) in list.iter().filter(|(_, e)| !e.is_empty()) {
                    *props.entry(format!("{} {}", c.kind.name(), crysirror_livemaker::props::name0(*p))).or_default() += 1;
                }
            }
            if let Args::TextIns { text, .. } = &c.args {
                *tp_versions.entry(text.version).or_default() += 1;
                for wd in &text.body {
                    match wd {
                        Wd::Event { event, .. } => {
                            let name = event.split("\r\n").next().unwrap_or_default().replace('\u{1}', "SYS:");
                            *events.entry(name).or_default() += 1;
                        }
                        Wd::Skipped(t) => *events.entry(format!("skipped type {t}")).or_default() += 1,
                        Wd::Img { .. } => *events.entry("<IMG>".into()).or_default() += 1,
                        Wd::Var { .. } => *events.entry("<VAR>".into()).or_default() += 1,
                        Wd::Div { .. } => *events.entry("<DIV>".into()).or_default() += 1,
                        _ => {}
                    }
                }
                for wd in &text.body {
                    match wd {
                        Wd::Char { real, .. } if real.text_speed != 100 => *events.entry(format!("SPEED {}", real.text_speed)).or_default() += 1,
                        Wd::Div { align, pad, no_height, .. } => *events.entry(format!("DIVX align={align} pad={pad:?} noh={no_height:?}")).or_default() += 1,
                        Wd::Indent { .. } => *events.entry("INDENT".into()).or_default() += 1,
                        Wd::Undent { .. } => *events.entry("UNDENT".into()).or_default() += 1,
                        _ => {}
                    }
                }
                for d in &text.decorators {
                    *events.entry(format!("DECO words={:?} bytes={:?} u7={} font={:?} ruby={} u10={:?} u11={:?}", d.words, d.bytes, d.unk7, d.unk8, !d.ruby.is_empty(), d.unk10, d.unk11)).or_default() += 1;
                }
                if !text.links.is_empty() {
                    *events.entry("links".into()).or_default() += text.links.len();
                }
            }
        }
    }
    let _ = Kind::If;
    if dump.is_some() {
        return Ok(());
    }
    println!("lsb versions {versions:?} tpword versions {tp_versions:?}");
    println!("parse failures {}: {:?}", failures.len(), failures.iter().take(5).collect::<Vec<_>>());
    println!("commands {kinds:#?}");
    println!("functions {fns:#?}");
    println!("text entries {events:#?}");
    if args.iter().any(|a| a == "--props") {
        println!("properties {props:#?}");
    }
    let _ = FuncStatus::Open;
    Ok(())
}
