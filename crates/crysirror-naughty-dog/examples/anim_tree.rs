// SPDX-License-Identifier: MPL-2.0
//! Evaluate player blend trees from an extracted `anim-player.bin`.
//! `anim_tree ANIM_PLAYER_BIN [MOVEMENT WEAPON [STATE[@INFO_OFFSET=VALUE,…]…]]`
//! Without states, every state is evaluated with zero inputs and failures
//! are listed. `NAMES=a.pak:b.pak` adds clip names from packages;
//! `MODULE=anim-npc` reads another animation module.
use anyhow::{Context, Result};
use crysirror_naughty_dog::{anim_state, anim_tree, dc::sid};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let bytes = std::fs::read(args.first().context("ANIM_PLAYER_BIN")?)?;
    let module = std::env::var("MODULE").unwrap_or_else(|_| "anim-player".into());
    let mut graph = anim_tree::Graph::load(&module, &bytes)?;
    let table = anim_state::parse_module(&graph.dc, graph.module)?;
    let mut names = sid_names(&bytes);
    let mut deltas = std::collections::HashSet::new();
    for p in std::env::var("NAMES").unwrap_or_default().split(':').filter(|p| !p.is_empty()) {
        let bytes = std::fs::read(p)?;
        names.extend(sid_names(&bytes));
        let loaded = crysirror_naughty_dog::mesh::Loaded::read(&crysirror_core::service::MemoryAssetReader(bytes.into()), 1 << 30)?;
        for (n, at) in crysirror_naughty_dog::anim::items(&loaded) {
            if loaded.u32(at + 4)? & 2 != 0 { deltas.insert(sid(n)); }
        }
    }
    let name = |s: u32| names.get(&s).cloned().unwrap_or_else(|| format!("{s:08x}"));
    println!("movement types {}: {}", graph.movement_types.len(), graph.movement_types.iter().map(|s| name(*s)).collect::<Vec<_>>().join(" "));
    println!("weapons {}: {}", graph.weapons.len(), graph.weapons.iter().map(|s| name(*s)).collect::<Vec<_>>().join(" "));
    let additive = |s: u32| deltas.contains(&s);
    if args.len() < 4 {
        let (mut ok, mut failed) = (0, 0);
        for s in &table.states {
            match graph.evaluate(s.tree, &anim_tree::Inputs::default(), &additive) {
                Ok(_) => ok += 1,
                Err(e) => {
                    failed += 1;
                    println!("{}: {e:#}", s.name);
                }
            }
        }
        println!("{ok} states evaluated, {failed} failed; initial {}", name(table.initial));
        if std::env::var_os("LIST").is_some() {
            println!("{}", table.states.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(" "));
        }
        return Ok(());
    }
    let movement = graph.movement_index(sid(&args[1])).or_else(|| args[1].parse().ok()).context("unknown movement type")?;
    let weapon = graph.weapon_index(sid(&args[2])).or_else(|| args[2].parse().ok()).context("unknown weapon")?;
    for spec in &args[3..] {
        let mut parts = spec.split('@');
        let state = parts.next().unwrap_or_default();
        let mut inputs = anim_tree::Inputs { instance: vec![(48, movement), (52, weapon)], ..Default::default() };
        for kv in parts.next().unwrap_or_default().split(',').filter(|s| !s.is_empty()) {
            let (k, v) = kv.split_once('=').context("OFFSET=VALUE")?;
            inputs.info.push((k.parse()?, v.parse()?));
        }
        let s = table.get(sid(state)).context("no such state")?;
        if std::env::var_os("LIST").is_some() {
            println!("  transitions: {}", s.transitions.iter().map(|t| format!("{}→{}", name(t.request), name(t.target))).collect::<Vec<_>>().join(" "));
        }
        println!("{spec}: {} reachable clips", graph.clips(s.tree).len());
        for l in graph.evaluate(s.tree, &inputs, &additive)? {
            println!("  {:6.3} {}{}", l.weight, name(l.clip), if l.additive { " (additive)" } else { "" });
        }
    }
    Ok(())
}

/// Names of the `StringId`s whose strings the module holds.
fn sid_names(bytes: &[u8]) -> std::collections::HashMap<u32, String> {
    let mut out = std::collections::HashMap::new();
    for chunk in bytes.split(|b| *b == 0) {
        let start = chunk.iter().rposition(|b| !(b.is_ascii_graphic())).map_or(0, |i| i + 1);
        if let Ok(s) = std::str::from_utf8(&chunk[start..]) {
            if s.len() >= 2 {
                out.insert(sid(s), s.to_string());
            }
        }
    }
    out
}
