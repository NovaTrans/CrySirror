// SPDX-License-Identifier: MPL-2.0
//! A walking route between two tiles of a map, as arrow-key steps, using
//! the runtime's passability (for building input tracks).
//!
//! cargo run --release -p crysirror-wolf --example route -- <Data> <map id> <x0> <y0> <x1> <y1>
use crysirror_wolf::data::{common_event::CommonEvents, database::Database, game_dat::GameDat, map::Map, tileset::Tilesets};
use crysirror_wolf::game::{Game, Project};
use crysirror_wolf::vars::Vars;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let data = std::path::Path::new(&a[1]);
    let read = |p: &str| std::fs::read(data.join(p));
    let game = GameDat::parse(&read("BasicData/Game.dat")?)?;
    let commons = CommonEvents::parse(&read("BasicData/CommonEvent.dat")?)?;
    let tilesets = Tilesets::parse(&read("BasicData/TileSetData.dat")?)?;
    let db = |n: &str| -> anyhow::Result<Database> { Database::parse(&read(&format!("BasicData/{n}.project"))?, &read(&format!("BasicData/{n}.dat"))?) };
    let n = commons.events.len();
    let vars = Vars::new(db("DataBase")?, db("CDataBase")?, db("SysDatabase")?, n);
    let id: i32 = a[2].parse()?;
    let file = vars.sysdb.string(0, id as usize, 0);
    let map = Rc::new(Map::parse(&std::fs::read(data.parent().unwrap().join(&file)).or_else(|_| read(file.trim_start_matches("Data/")))?)?);
    let mut g = Game::new(Rc::new(Project::new(game, commons, tilesets)), vars, 1);
    g.enter_map(id, map);
    let p: Vec<i32> = a[3..7].iter().map(|s| s.parse().unwrap()).collect();
    let (start, goal) = ((2 * p[0], 2 * p[1]), (2 * p[2], 2 * p[3]));
    let mut prev: HashMap<(i32, i32), ((i32, i32), u8)> = HashMap::new();
    let mut q = VecDeque::from([start]);
    prev.insert(start, (start, 0));
    while let Some((x, y)) = q.pop_front() {
        if (x, y) == goal {
            break;
        }
        for (d, dx, dy) in [(2u8, 0, 2), (4, -2, 0), (6, 2, 0), (8, 0, -2)] {
            let next = (x + dx, y + dy);
            // The goal itself may be an event (a door) that blocks.
            if !prev.contains_key(&next) && (next == goal || g.can_move(None, x, y, d, 2)) {
                prev.insert(next, ((x, y), d));
                q.push_back(next);
            }
        }
    }
    anyhow::ensure!(prev.contains_key(&goal), "no route");
    let mut steps = Vec::new();
    let mut at = goal;
    while at != start {
        let (from, d) = prev[&at];
        steps.push(match d {
            2 => "down",
            4 => "left",
            6 => "right",
            _ => "up",
        });
        at = from;
    }
    steps.reverse();
    println!("{}", steps.join(" "));
    Ok(())
}
