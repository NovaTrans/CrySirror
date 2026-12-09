// SPDX-License-Identifier: MPL-2.0
//! Writes two authored RPG Maker projects ("Lantern Road" for 2000 and 2003)
//! with procedurally drawn graphics and synthesized audio. No original
//! RPG Maker material is used.
//!
//!     cargo run --release -p crysirror-rpg2k --example make_fixture -- <out>
use crysirror_rpg2k::interp::code as c;
use crysirror_rpg2k::lcf::*;
use std::path::Path;

fn png(path: &Path, w: u32, h: u32, palette: &[[u8; 3]], f: impl Fn(u32, u32) -> u8) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut out = Vec::new();
    {
        let mut e = png::Encoder::new(&mut out, w, h);
        e.set_color(png::ColorType::Indexed);
        e.set_depth(png::BitDepth::Eight);
        let mut pal = Vec::new();
        for p in palette {
            pal.extend(p);
        }
        e.set_palette(pal);
        let mut wr = e.write_header().unwrap();
        let data: Vec<u8> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| f(x, y)).collect();
        wr.write_image_data(&data).unwrap();
    }
    std::fs::write(path, out).unwrap();
}

fn wav(path: &Path, freqs: &[f32], seconds: f32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let rate = 22050u32;
    let n = (rate as f32 * seconds) as usize;
    let mut pcm = Vec::with_capacity(n * 2);
    for i in 0..n {
        let t = i as f32 / rate as f32;
        let k = (t / seconds * freqs.len() as f32) as usize;
        let f = freqs[k.min(freqs.len() - 1)];
        let env = (1. - (i as f32 / n as f32)).max(0.2);
        let v = ((t * f * std::f32::consts::TAU).sin() * 9000. * env) as i16;
        pcm.extend(v.to_le_bytes());
    }
    let mut out = Vec::new();
    out.extend(b"RIFF");
    out.extend((36 + pcm.len() as u32).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend((rate * 2).to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend((pcm.len() as u32).to_le_bytes());
    out.extend(pcm);
    std::fs::write(path, out).unwrap();
}

const PAL: [[u8; 3]; 16] = [
    [255, 0, 255], // 0: transparent key
    [0, 0, 0],
    [255, 255, 255],
    [40, 48, 120],
    [90, 110, 200],
    [70, 150, 60],
    [120, 120, 130],
    [200, 60, 60],
    [240, 220, 80],
    [120, 80, 40],
    [60, 160, 220],
    [250, 180, 140],
    [160, 60, 200],
    [30, 90, 40],
    [200, 200, 220],
    [255, 140, 0],
];

fn graphics(root: &Path) {
    // System: background (0,0), frame (32,0), cursors (64,0)/(96,0), arrows
    // (40,8)/(40,16), shadow (16,32), timer digits (32..120,32), colours (0,48).
    png(&root.join("System/System.png"), 160, 80, &PAL, |x, y| {
        match (x, y) {
            (0..=31, 0..=31) => 3 + ((x + y) / 16 % 2) as u8,
            (32..=63, 0..=31) => {
                let (lx, ly) = (x - 32, y);
                if lx < 2 || ly < 2 || lx > 29 || ly > 29 { 2 } else { 0 }
            }
            (64..=127, 0..=31) => {
                let lx = (x - 64) % 32;
                let border = lx < 2 || y < 2 || lx > 29 || y > 29;
                if border { if x < 96 { 8 } else { 15 } } else { 0 }
            }
            (16..=31, 32..=47) => 1,
            (32..=119, 32..=47) => {
                let d = (x - 32) / 8;
                let (lx, ly) = ((x - 32) % 8, y - 32);
                if (1..7).contains(&lx) && (2..14).contains(&ly) && (lx + ly + d) % 3 != 0 { 2 } else { 0 }
            }
            (0..=159, 48..=79) => {
                let color = (x / 16) + (y - 48) / 16 * 10;
                match color {
                    0 => 2,
                    1 => 10,
                    2 => 5,
                    3 => 6,
                    4 => 8,
                    5 => 7,
                    9 => 15,
                    _ => 14,
                }
            }
            _ => 0,
        }
    });
    // Chipset: E tiles at column 12: 0 grass, 1 wall, 2 path; F tiles at column 18 row 8: 0 blank, 1 tree, 2 counter.
    png(&root.join("ChipSet/Field.png"), 480, 256, &PAL, |x, y| {
        let (cx, cy) = (x / 16, y / 16);
        let (lx, ly) = (x % 16, y % 16);
        match (cx, cy) {
            (12, 0) => if (lx * 7 + ly * 3) % 11 == 0 { 13 } else { 5 },
            (13, 0) => if ly % 8 == 0 || (lx + if ly >= 8 { 8 } else { 0 }) % 16 == 0 { 1 } else { 6 },
            (14, 0) => 9,
            (19, 8) => {
                let dx = lx as i32 - 8;
                let dy = ly as i32 - 6;
                if dx * dx + dy * dy < 30 { 13 } else if (7..9).contains(&lx) && ly > 10 { 9 } else { 0 }
            }
            (20, 8) => if ly > 4 && ly < 12 { 9 } else { 0 },
            _ => 0,
        }
    });
    // Characters: 4x2 sheets of 3x4 frames of 24x32.
    png(&root.join("CharSet/People.png"), 288, 256, &PAL, |x, y| {
        let idx = x / 72 + y / 128 * 4;
        let (fx, fy) = (x % 24, y % 32);
        let frame = (x % 72) / 24;
        let dir = (y % 128) / 32;
        let body = [7, 10, 12, 15, 8, 5, 4, 9][idx as usize];
        let head = fy >= 4 && fy < 14 && fx >= 7 && fx < 17;
        let torso = fy >= 14 && fy < 26 && fx >= 6 && fx < 18;
        let legs = fy >= 26 && fy < 31 && ((fx >= 7 && fx < 11 && frame != 2) || (fx >= 13 && fx < 17 && frame != 0));
        let eye = head && fy == 8 && match dir {
            0 => false,
            1 => fx == 14,
            2 => fx == 10 || fx == 14,
            _ => fx == 9,
        };
        if eye { 1 } else if head { 11 } else if torso { body } else if legs { 1 } else { 0 }
    });
    png(&root.join("FaceSet/Faces.png"), 192, 192, &PAL, |x, y| {
        let idx = x / 48 + y / 48 * 4;
        let (lx, ly) = (x % 48, y % 48);
        let dx = lx as i32 - 24;
        let dy = ly as i32 - 26;
        if dx * dx + dy * dy < 300 { if ly == 22 && (lx == 18 || lx == 30) { 1 } else { 11 } } else { [3, 4, 12, 13][(idx % 4) as usize] }
    });
    png(&root.join("Title/Lantern.png"), 320, 240, &PAL, |x, y| {
        let dx = x as i32 - 160;
        let dy = y as i32 - 90;
        if dx * dx + dy * dy < 900 { 8 } else if y > 180 { 13 } else { 3 + ((y / 40) % 2) as u8 }
    });
    png(&root.join("GameOver/Dusk.png"), 320, 240, &PAL, |_, y| if y > 120 { 1 } else { 7 });
    png(&root.join("Monster/Slime.png"), 64, 48, &PAL, |x, y| {
        let dx = x as i32 - 32;
        let dy = y as i32 - 32;
        if dx * dx * 3 / 4 + dy * dy * 2 < 600 && y > 8 { if y == 26 && (x == 24 || x == 40) { 1 } else { 10 } } else { 0 }
    });
    png(&root.join("Backdrop/Plain.png"), 320, 240, &PAL, |_, y| if y < 100 { 4 } else { 5 });
    png(&root.join("Battle/Spark.png"), 480, 96, &PAL, |x, y| {
        let cell = x / 96;
        let dx = (x % 96) as i32 - 48;
        let dy = y as i32 - 48;
        let r = (cell as i32 + 1) * 8;
        let d = dx * dx + dy * dy;
        if d < r * r && d > (r - 5) * (r - 5) { 8 } else { 0 }
    });
    png(&root.join("Picture/Moon.png"), 64, 64, &PAL, |x, y| {
        let dx = x as i32 - 32;
        let dy = y as i32 - 32;
        if dx * dx + dy * dy < 900 { 8 } else { 0 }
    });
    png(&root.join("Panorama/Sky.png"), 320, 240, &PAL, |_, y| if y < 120 { 4 } else { 3 });
}

fn audio(root: &Path) {
    wav(&root.join("Music/Field.wav"), &[262., 330., 392., 330.], 2.0);
    wav(&root.join("Music/Battle.wav"), &[392., 440., 494., 523.], 2.0);
    wav(&root.join("Music/Victory.wav"), &[523., 659., 784.], 1.0);
    wav(&root.join("Music/Title.wav"), &[220., 277., 330.], 2.0);
    for (name, f) in [("Cursor", 880.), ("Decision", 1046.), ("Cancel", 440.), ("Buzzer", 110.), ("Battle", 330.), ("Escape", 600.), ("Attack", 200.), ("Damage", 150.), ("Evasion", 700.), ("Kill", 90.), ("Item", 990.), ("Chest", 1320.)] {
        wav(&root.join(format!("Sound/{name}.wav")), &[f], 0.15);
    }
}

fn snd(name: &str) -> Sound {
    Sound { name: name.into(), volume: 100, tempo: 100, balance: 50 }
}
fn mus(name: &str) -> Music {
    Music { name: name.into(), fadein: 0, volume: 100, tempo: 100, balance: 50 }
}
fn cmd(code: i32, indent: i32, s: &str, p: &[i32]) -> EventCommand {
    EventCommand { code, indent, string: s.into(), parameters: p.to_vec() }
}

fn database(is2k3: bool) -> Database {
    let mut db = Database::default();
    db.system.ldb_id = if is2k3 { 2003 } else { 0 };
    db.system.title_name = "Lantern".into();
    db.system.gameover_name = "Dusk".into();
    db.system.system_name = "System".into();
    db.system.party = vec![1, 2];
    db.system.title_music = mus("Title");
    db.system.battle_music = mus("Battle");
    db.system.battle_end_music = mus("Victory");
    db.system.inn_music = mus("Victory");
    db.system.gameover_music = mus("Title");
    db.system.cursor_se = snd("Cursor");
    db.system.decision_se = snd("Decision");
    db.system.cancel_se = snd("Cancel");
    db.system.buzzer_se = snd("Buzzer");
    db.system.battle_se = snd("Battle");
    db.system.escape_se = snd("Escape");
    db.system.enemy_attack_se = snd("Attack");
    db.system.enemy_damaged_se = snd("Damage");
    db.system.actor_damaged_se = snd("Damage");
    db.system.dodge_se = snd("Evasion");
    db.system.enemy_death_se = snd("Kill");
    db.system.item_se = snd("Item");
    db.system.transition_out = 1;
    db.system.transition_in = 7;
    db.system.battle_start_fadeout = 0;
    db.system.battle_start_fadein = 0;
    db.system.battle_end_fadeout = 0;
    db.system.battle_end_fadein = 0;
    db.system.show_title = true;
    db.system.menu_commands = vec![1, 2, 3, 4, 5];
    let t = &mut db.terms;
    for (field, text) in [
        (&mut t.new_game, "New Game"),
        (&mut t.load_game, "Continue"),
        (&mut t.exit_game, "Shutdown"),
        (&mut t.command_item, "Item"),
        (&mut t.command_skill, "Skill"),
        (&mut t.menu_equipment, "Equip"),
        (&mut t.menu_save, "Save"),
        (&mut t.menu_quit, "Quit"),
        (&mut t.status, "Status"),
        (&mut t.gold, "G"),
        (&mut t.battle_fight, "Fight"),
        (&mut t.battle_auto, "Auto"),
        (&mut t.battle_escape, "Escape"),
        (&mut t.command_attack, "Attack"),
        (&mut t.command_defend, "Defend"),
        (&mut t.encounter, " appears!"),
        (&mut t.victory, "Victory!"),
        (&mut t.defeat, "Defeated..."),
        (&mut t.exp_received, " EXP gained."),
        (&mut t.gold_recieved_b, " found."),
        (&mut t.attacking, " attacks!"),
        (&mut t.enemy_damaged, " damage."),
        (&mut t.actor_damaged, " damage."),
        (&mut t.lvl_short, "Lv"),
        (&mut t.hp_short, "HP"),
        (&mut t.sp_short, "MP"),
        (&mut t.exp_short, "E"),
        (&mut t.normal_status, "Normal"),
        (&mut t.save_game_message, "Save to which file?"),
        (&mut t.load_game_message, "Load which file?"),
        (&mut t.file, "File"),
        (&mut t.yes, "Yes"),
        (&mut t.no, "No"),
        (&mut t.exit_game_message, "Return to title?"),
        (&mut t.shop_greeting1, "Welcome!"),
        (&mut t.shop_buy1, "Buy"),
        (&mut t.shop_sell1, "Sell"),
        (&mut t.shop_leave1, "Leave"),
        (&mut t.shop_buy_select1, "What will you buy?"),
        (&mut t.shop_buy_number1, "How many?"),
        (&mut t.shop_purchased1, "Thank you!"),
        (&mut t.inn_a_greeting_1, "Rest for "),
        (&mut t.inn_a_greeting_2, "?"),
        (&mut t.inn_a_greeting_3, "Sleep well."),
        (&mut t.inn_a_accept, "Stay"),
        (&mut t.inn_a_cancel, "Leave"),
        (&mut t.level_up, " up!"),
        (&mut t.level, " level"),
        (&mut t.attack, "Atk"),
        (&mut t.defense, "Def"),
        (&mut t.spirit, "Spi"),
        (&mut t.agility, "Agi"),
        (&mut t.weapon, "Weapon"),
        (&mut t.shield, "Shield"),
        (&mut t.armor, "Armor"),
        (&mut t.helmet, "Helmet"),
        (&mut t.accessory, "Other"),
        (&mut t.possessed_items, "Owned"),
        (&mut t.equipped_items, "Equip"),
    ] {
        *field = text.into();
    }
    let final_level = if is2k3 { 99 } else { 50 };
    for (id, name, face, idx) in [(1, "Rin", "Faces", 0), (2, "Oda", "Faces", 1)] {
        let mut a = Actor { id, name: name.into(), title: "Walker".into(), character_name: "People".into(), character_index: idx, face_name: face.into(), face_index: idx, initial_level: 1, final_level, exp_base: 30, exp_inflation: 30, unarmed_animation: 1, battle_x: 240 + id * 10, battle_y: 70 + id * 30, ..Default::default() };
        a.parameters.setup(final_level);
        for l in 0..final_level as usize {
            a.parameters.maxhp[l] = (60 + l as i32 * 12) as i16;
            a.parameters.maxsp[l] = (20 + l as i32 * 4) as i16;
            a.parameters.attack[l] = (20 + l as i32 * 3) as i16;
            a.parameters.defense[l] = (14 + l as i32 * 2) as i16;
            a.parameters.spirit[l] = (16 + l as i32 * 2) as i16;
            a.parameters.agility[l] = (18 + l as i32 * 2 + id * 3) as i16;
        }
        a.skills.push(Learning { id: 1, level: 1, skill_id: 1 });
        a.initial_equipment = Equipment { weapon_id: 3, ..Default::default() };
        db.actors.push(a);
    }
    db.skills.push(Skill { id: 1, name: "Mend".into(), description: "Restore HP.".into(), using_message1: " casts Mend!".into(), sp_cost: 4, scope: 3, power: 30, hit: 100, variance: 2, affect_hp: true, occasion_field: true, occasion_battle: true, animation_id: 1, magical_rate: 2, ..Default::default() });
    db.skills.push(Skill { id: 2, name: "Spark".into(), description: "Strike a foe.".into(), using_message1: " casts Spark!".into(), sp_cost: 3, scope: 0, power: 25, hit: 100, variance: 3, affect_hp: true, occasion_battle: true, animation_id: 1, magical_rate: 3, ..Default::default() });
    db.items.push(Item { id: 1, name: "Tonic".into(), description: "Restores 50 HP.".into(), type_: 6, price: 20, recover_hp: 50, occasion_field1: true, ..Default::default() });
    db.items.push(Item { id: 2, name: "Lamp Key".into(), description: "Opens the gate.".into(), type_: 0, price: 0, ..Default::default() });
    db.items.push(Item { id: 3, name: "Staff".into(), description: "A plain staff.".into(), type_: 1, price: 40, atk_points1: 8, hit: 90, animation_id: 1, actor_set: vec![true, true], ..Default::default() });
    db.items.push(Item { id: 4, name: "Vest".into(), description: "Light armor.".into(), type_: 3, price: 30, def_points1: 6, actor_set: vec![true, true], ..Default::default() });
    db.enemies.push(Enemy { id: 1, name: "Slime".into(), battler_name: "Slime".into(), max_hp: 40, max_sp: 0, attack: 18, defense: 6, spirit: 6, agility: 10, exp: 12, gold: 15, drop_id: 1, drop_prob: 100, actions: vec![EnemyAction { id: 1, kind: 0, basic: 0, rating: 5, ..Default::default() }], ..Default::default() });
    db.troops.push(Troop { id: 1, name: "Slimes".into(), members: vec![TroopMember { id: 1, enemy_id: 1, x: 110, y: 90, invisible: false }, TroopMember { id: 2, enemy_id: 1, x: 190, y: 100, invisible: false }], terrain_set: vec![true; 2], ..Default::default() });
    db.terrains.push(Terrain { id: 1, name: "Grass".into(), encounter_rate: 100, background_name: "Plain".into(), boat_pass: false, ship_pass: false, airship_pass: true, airship_land: true, ..Default::default() });
    db.terrains.push(Terrain { id: 2, name: "Path".into(), encounter_rate: 0, background_name: "Plain".into(), ..Default::default() });
    db.attributes.push(Attribute { id: 1, name: "Blunt".into(), type_: 0, a_rate: 300, b_rate: 200, c_rate: 100, d_rate: 50, e_rate: 0 });
    db.states.push(State { id: 1, name: "Down".into(), type_: 1, color: 5, priority: 100, restriction: 1, message_actor: " falls.".into(), message_enemy: " is defeated.".into(), a_rate: 100, b_rate: 100, c_rate: 100, d_rate: 100, e_rate: 100, ..Default::default() });
    db.states.push(State { id: 2, name: "Poison".into(), type_: 1, color: 2, priority: 10, hold_turn: 0, hp_change_type: 2, hp_change_val: 3, hp_change_map_steps: 1, hp_change_map_val: 1, message_actor: " is poisoned.".into(), message_recovery: " recovers.".into(), a_rate: 100, b_rate: 80, c_rate: 60, d_rate: 30, e_rate: 0, ..Default::default() });
    let mut anim = Animation { id: 1, name: "Spark".into(), animation_name: "Spark".into(), scope: 0, position: 1, ..Default::default() };
    for f in 0..5 {
        anim.frames.push(AnimationFrame { id: f + 1, cells: vec![AnimationCellData { id: 1, valid: 1, cell_id: f, x: 0, y: 0, zoom: 100, tone_red: 100, tone_green: 100, tone_blue: 100, tone_gray: 100, transparency: 0 }] });
    }
    anim.timings.push(AnimationTiming { id: 1, frame: 1, se: snd("Attack"), flash_scope: 1, flash_red: 31, flash_green: 31, flash_blue: 31, flash_power: 16, screen_shake: 0 });
    db.animations.push(anim);
    let mut chip = Chipset { id: 1, name: "Field".into(), chipset_name: "Field".into(), ..Default::default() };
    chip.terrain_data = vec![1; 162];
    chip.terrain_data[18 + 2] = 2;
    chip.passable_data_lower = vec![15; 162];
    chip.passable_data_lower[18 + 1] = 0;
    chip.passable_data_upper = vec![15; 144];
    chip.passable_data_upper[0] = 31;
    chip.passable_data_upper[1] = 0;
    chip.passable_data_upper[2] = 0x40 | 0x10;
    db.chipsets.push(chip);
    for i in 1..=10 {
        db.switches.push(Switch { id: i, name: format!("S{i}").as_str().into() });
        db.variables.push(Variable { id: i, name: format!("V{i}").as_str().into() });
    }
    // Common event 1 (parallel on switch 5): counts frames into variable 5.
    db.commonevents.push(CommonEvent { id: 1, name: "Clock".into(), trigger: 4, switch_flag: true, switch_id: 5, event_commands: vec![cmd(c::CONTROL_VARS, 0, "", &[0, 5, 5, 1, 0, 1, 0]), cmd(c::WAIT, 0, "", &[1])] });
    if is2k3 {
        db.battlecommands.battle_type = 2;
        db.battlecommands.commands = vec![
            BattleCommand { id: 1, name: "Attack".into(), type_: 0 },
            BattleCommand { id: 2, name: "Skill".into(), type_: 1 },
            BattleCommand { id: 3, name: "Defend".into(), type_: 3 },
            BattleCommand { id: 4, name: "Item".into(), type_: 4 },
        ];
        for a in &mut db.actors {
            a.battle_commands = vec![1, 2, 3, 4, -1, -1, -1];
        }
        db.classes.push(Class { id: 1, name: "Scout".into(), ..Default::default() });
    }
    db
}

fn page(trigger: i32, sprite: &str, index: i32, commands: Vec<EventCommand>) -> EventPage {
    let mut cmds = commands;
    cmds.push(EventCommand::default());
    cmds.pop();
    EventPage { id: 1, character_name: sprite.into(), character_index: index, character_direction: 2, character_pattern: 1, move_type: 0, move_frequency: 3, trigger, layer: 1, move_speed: 3, animation_type: 0, event_commands: cmds, move_route: MoveRoute { repeat: true, ..Default::default() }, ..Default::default() }
}

fn map1() -> Map {
    let (w, h) = (20, 15);
    let mut lower = vec![5000i16; (w * h) as usize];
    let mut upper = vec![10000i16; (w * h) as usize];
    for x in 0..w {
        lower[x as usize] = 5001;
        lower[((h - 1) * w + x) as usize] = 5001;
    }
    for y in 0..h {
        lower[(y * w) as usize] = 5001;
        lower[(y * w + w - 1) as usize] = 5001;
    }
    for x in 1..w - 1 {
        lower[(7 * w + x) as usize] = 5002;
    }
    upper[(3 * w + 3) as usize] = 10001;
    upper[(3 * w + 16) as usize] = 10001;
    // A counter tile between the player and the shopkeeper.
    upper[(10 * w + 14) as usize] = 10002;
    lower[(10 * w + 14) as usize] = 5002;
    let mut m = Map { chipset_id: 1, width: w, height: h, lower_layer: lower, upper_layer: upper, parallax_flag: false, ..Default::default() };
    // 1: Guide (action): face, message, choice, item, switch, variable, sound.
    let guide = vec![
        cmd(c::CHANGE_FACE_GRAPHIC, 0, "Faces", &[2, 0, 0]),
        cmd(c::SHOW_MESSAGE, 0, "Welcome to Lantern Road.", &[]),
        cmd(c::SHOW_MESSAGE_2, 0, "Gold \\$ for \\N[1]: take this tonic.", &[]),
        cmd(c::SHOW_CHOICE, 0, "Yes/No", &[2]),
        cmd(c::SHOW_CHOICE_OPTION, 0, "Yes", &[0]),
        cmd(c::CHANGE_ITEMS, 1, "", &[0, 0, 1, 0, 2]),
        cmd(c::CONTROL_VARS, 1, "", &[0, 1, 1, 0, 0, 7, 0]),
        cmd(c::PLAY_SOUND, 1, "Chest", &[100, 100, 50]),
        cmd(c::END, 1, "", &[]),
        cmd(c::SHOW_CHOICE_OPTION, 0, "No", &[1]),
        cmd(c::CONTROL_VARS, 1, "", &[0, 1, 1, 0, 0, 3, 0]),
        cmd(c::END, 1, "", &[]),
        cmd(c::SHOW_CHOICE_END, 0, "", &[]),
        cmd(c::CONTROL_SWITCHES, 0, "", &[0, 1, 1, 0]),
        cmd(c::CHANGE_GOLD, 0, "", &[0, 0, 100]),
        cmd(c::SHOW_MESSAGE, 0, "Variable 1 is \\V[1].", &[]),
    ];
    let mut e1 = Event { id: 1, name: "Guide".into(), x: 6, y: 5, pages: vec![page(0, "People", 2, guide)] };
    // Second page after switch 1: different text.
    let mut p2 = page(0, "People", 2, vec![cmd(c::SHOW_MESSAGE, 0, "Safe travels.", &[])]);
    p2.id = 2;
    p2.condition.flags = 1;
    p2.condition.switch_a_id = 1;
    e1.pages.push(p2);
    m.events.push(e1);
    // 2: Shopkeeper behind the counter.
    m.events.push(Event { id: 2, name: "Shop".into(), x: 15, y: 10, pages: vec![page(0, "People", 3, vec![cmd(c::OPEN_SHOP, 0, "", &[0, 0, 0, 0, 1, 3, 4])])] });
    // 3: Inn keeper.
    m.events.push(Event { id: 3, name: "Inn".into(), x: 10, y: 3, pages: vec![page(0, "People", 4, vec![cmd(c::SHOW_INN, 0, "", &[0, 10, 1]), cmd(c::STAY, 0, "", &[]), cmd(c::CONTROL_SWITCHES, 1, "", &[0, 2, 2, 0]), cmd(c::END, 1, "", &[]), cmd(c::NO_STAY, 0, "", &[]), cmd(c::END, 1, "", &[]), cmd(c::END_INN, 0, "", &[])])] });
    // 4: Effects stone: picture, tint, flash, shake, weather, wait.
    m.events.push(Event {
        id: 4,
        name: "Stone".into(),
        x: 3,
        y: 10,
        pages: vec![page(
            0,
            "People",
            5,
            vec![
                cmd(c::SHOW_PICTURE, 0, "Moon", &[1, 0, 260, 50, 0, 100, 0, 1, 100, 100, 100, 100, 0, 0]),
                cmd(c::MOVE_PICTURE, 0, "", &[1, 0, 200, 60, 0, 150, 20, 0, 100, 100, 100, 100, 1, 8, 10, 1]),
                cmd(c::TINT_SCREEN, 0, "", &[80, 80, 140, 100, 5, 1]),
                cmd(c::FLASH_SCREEN, 0, "", &[31, 31, 0, 31, 3, 0]),
                cmd(c::SHAKE_SCREEN, 0, "", &[3, 5, 3, 1]),
                cmd(c::WEATHER_EFFECTS, 0, "", &[1, 1]),
                cmd(c::WAIT, 0, "", &[5]),
                cmd(c::TINT_SCREEN, 0, "", &[100, 100, 100, 100, 3, 1]),
                cmd(c::WEATHER_EFFECTS, 0, "", &[0, 0]),
                cmd(c::CONTROL_SWITCHES, 0, "", &[0, 3, 3, 0]),
            ],
        )],
    });
    // 5: Battle trigger (touch).
    m.events.push(Event {
        id: 5,
        name: "Slimes".into(),
        x: 10,
        y: 12,
        pages: vec![page(
            1,
            "People",
            6,
            vec![
                cmd(c::ENEMY_ENCOUNTER, 0, "", &[0, 1, 0, 1, 1, 0, 0, 0, 0]),
                cmd(c::VICTORY_HANDLER, 0, "", &[]),
                cmd(c::CONTROL_SWITCHES, 1, "", &[0, 4, 4, 0]),
                cmd(c::ERASE_EVENT, 1, "", &[]),
                cmd(c::END, 1, "", &[]),
                cmd(c::ESCAPE_HANDLER, 0, "", &[]),
                cmd(c::END, 1, "", &[]),
                cmd(c::DEFEAT_HANDLER, 0, "", &[]),
                cmd(c::FULL_HEAL, 1, "", &[0, 0]),
                cmd(c::END, 1, "", &[]),
                cmd(c::END_BATTLE, 0, "", &[]),
            ],
        )],
    });
    // 6: Gate to map 2 (touch on the right wall gap).
    m.events.push(Event { id: 6, name: "Gate".into(), x: 18, y: 7, pages: vec![{
        let mut p = page(1, "", 0, vec![cmd(c::TELEPORT, 0, "", &[2, 2, 5]), cmd(c::CONTROL_SWITCHES, 0, "", &[0, 6, 6, 0])]);
        p.layer = 0;
        p
    }] });
    // 7: Parallel starter for the common event clock.
    m.events.push(Event { id: 7, name: "Clock".into(), x: 0, y: 0, pages: vec![{
        let mut p = page(4, "", 0, vec![cmd(c::CONTROL_SWITCHES, 0, "", &[0, 5, 5, 0]), cmd(c::ERASE_EVENT, 0, "", &[])]);
        p.layer = 0;
        p
    }] });
    m
}

fn map2() -> Map {
    let (w, h) = (15, 10);
    let lower = vec![5002i16; (w * h) as usize];
    let upper = vec![10000i16; (w * h) as usize];
    let mut m = Map { chipset_id: 1, width: w, height: h, lower_layer: lower, upper_layer: upper, parallax_flag: true, parallax_name: "Sky".into(), ..Default::default() };
    m.events.push(Event { id: 1, name: "Return".into(), x: 1, y: 5, pages: vec![{
        let mut p = page(1, "", 0, vec![cmd(c::TELEPORT, 0, "", &[1, 17, 7])]);
        p.layer = 0;
        p
    }] });
    // Autostart greeting once (switch 7 guards it).
    let mut p = page(3, "", 0, vec![cmd(c::SHOW_MESSAGE, 0, "The far side of the road.", &[]), cmd(c::CONTROL_SWITCHES, 0, "", &[0, 7, 7, 0])]);
    p.layer = 0;
    let mut quiet = page(0, "", 0, vec![]);
    quiet.id = 2;
    quiet.condition.flags = 1;
    quiet.condition.switch_a_id = 7;
    m.events.push(Event { id: 2, name: "Greeting".into(), x: 0, y: 0, pages: vec![p, quiet] });
    m
}

fn tree() -> TreeMap {
    let mut t = TreeMap::default();
    t.maps.push(MapInfo { id: 0, name: "Lantern Road".into(), type_: 0, ..Default::default() });
    t.maps.push(MapInfo { id: 1, name: "Road".into(), parent_map: 0, type_: 1, music_type: 2, music: mus("Field"), encounter_steps: 0, ..Default::default() });
    t.maps.push(MapInfo { id: 2, name: "Far side".into(), parent_map: 0, type_: 1, music_type: 2, music: mus("Field"), encounter_steps: 0, ..Default::default() });
    t.tree_order = vec![0, 1, 2];
    t.start.party_map_id = 1;
    t.start.party_x = 6;
    t.start.party_y = 7;
    t
}

fn main() {
    let out = std::env::args().nth(1).expect("output directory");
    for (dir, is2k3) in [("LanternRoad2000", false), ("LanternRoad2003", true)] {
        let root = Path::new(&out).join(dir);
        std::fs::create_dir_all(&root).unwrap();
        graphics(&root);
        audio(&root);
        let db = database(is2k3);
        std::fs::write(root.join("RPG_RT.ldb"), db.save()).unwrap();
        std::fs::write(root.join("RPG_RT.lmt"), tree().save(is2k3)).unwrap();
        std::fs::write(root.join("Map0001.lmu"), map1().save(is2k3)).unwrap();
        std::fs::write(root.join("Map0002.lmu"), map2().save(is2k3)).unwrap();
        std::fs::write(root.join("RPG_RT.ini"), "[RPG_RT]\r\nGameTitle=Lantern Road\r\nFullPackageFlag=1\r\n").unwrap();
        // Round trip check of what was written.
        let back = Database::load(&std::fs::read(root.join("RPG_RT.ldb")).unwrap()).unwrap();
        assert_eq!(back.is2k3(), is2k3);
        println!("{}", root.display());
    }
}
