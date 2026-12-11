// SPDX-License-Identifier: MPL-2.0
//! The sample projects of the official editor packages 2.00, 2.2961, 3.06
//! and 3.739 (downloaded into `local/reference/wolf`, never committed).
use crysirror_wolf::data::{common_event::CommonEvents, database::Database, game_dat::GameDat, map::Map, tileset::Tilesets};
use std::path::PathBuf;

fn roots() -> Vec<PathBuf> {
    let base = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../local/reference/wolf"));
    ["WolfRPGEditor_200/WOLF_RPG_Editor2", "WolfRPGEditor_22961/WOLF_RPG_Editor2", "WolfRPGEditor_3.06/WOLF_RPG_Editor3", "WolfRPGEditor_3.739/WOLF_RPG_Editor3"]
        .iter()
        .map(|p| base.join(p).join("Data"))
        .collect()
}

#[test]
#[ignore = "requires the official editor packages in local/reference/wolf"]
fn sample_projects_parse_to_their_end() {
    for root in roots() {
        let basic = root.join("BasicData");
        let read = |n: &str| std::fs::read(basic.join(n)).unwrap();
        let g = GameDat::parse(&read("Game.dat")).unwrap_or_else(|e| panic!("{root:?} Game.dat: {e:#}"));
        let ce = CommonEvents::parse(&read("CommonEvent.dat")).unwrap_or_else(|e| panic!("{root:?} CommonEvent.dat: {e:#}"));
        let commands: usize = ce.events.iter().map(|e| e.commands.len()).sum();
        let ts = Tilesets::parse(&read("TileSetData.dat")).unwrap_or_else(|e| panic!("{root:?} TileSetData.dat: {e:#}"));
        assert!(ts.sets.iter().all(|s| s.tags.len() == s.flags.len()));
        let mut dbs = Vec::new();
        for name in ["DataBase", "CDataBase", "SysDatabase"] {
            let db = Database::parse(&read(&format!("{name}.project")), &read(&format!("{name}.dat"))).unwrap_or_else(|e| panic!("{root:?} {name}: {e:#}"));
            dbs.push(format!("{name} {}", db.types.len()));
        }
        let mut maps = Vec::new();
        for entry in std::fs::read_dir(root.join("MapData")).unwrap() {
            let p = entry.unwrap().path();
            let m = Map::parse(&std::fs::read(&p).unwrap()).unwrap_or_else(|e| panic!("{p:?}: {e:#}"));
            maps.push(format!("{}×{}/{}ev", m.width, m.height, m.events.len()));
        }
        eprintln!("{:?}: title {:?}, {} common events ({commands} commands, v{:#x}), {dbs:?}, maps {maps:?}", root.parent().unwrap().parent().unwrap().file_name().unwrap(), g.title, ce.events.len(), ce.version);
    }
}

/// Recomputing every autotile from its neighbours (the rule 242 uses after
/// an overwrite) reproduces the editor's stored quarters.
#[test]
#[ignore = "requires the official editor packages in local/reference/wolf"]
fn autotile_patterns_match_the_editor() {
    for root in roots() {
        let mut total = 0usize;
        let mut differ = Vec::new();
        for entry in std::fs::read_dir(root.join("MapData")).unwrap() {
            let path = entry.unwrap().path();
            if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mps")) {
                continue;
            }
            let map = Map::parse(&std::fs::read(&path).unwrap()).unwrap();
            for layer in 0..map.layer_count {
                for y in 0..map.height as i32 {
                    for x in 0..map.width as i32 {
                        let stored = map.tile(layer, x as u32, y as u32);
                        if let Some(v) = crysirror_wolf::game::autotile_value(&map, layer, x, y) {
                            total += 1;
                            // `x00000` is left for the runtime to pattern.
                            if v != stored && stored % 100_000 != 0 {
                                differ.push(format!("{:?} L{layer} ({x},{y}) stored {stored} computed {v}", path.file_name().unwrap()));
                            }
                        }
                    }
                }
            }
        }
        assert!(total > 0);
        assert!(differ.is_empty(), "{root:?}: {} of {total} differ, e.g. {:?}", differ.len(), &differ[..differ.len().min(8)]);
    }
}
