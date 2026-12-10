// SPDX-License-Identifier: MPL-2.0
//! Interpreter, message and battle checks on an in-memory project.
use crysirror_rpg2k::battle::{Act, B};
use crysirror_rpg2k::game::{BattleArgs, Game};
use crysirror_rpg2k::interp::{Interp, code as c};
use crysirror_rpg2k::lcf::*;
use std::rc::Rc;

fn cmd(code: i32, indent: i32, s: &str, p: &[i32]) -> EventCommand {
    EventCommand { code, indent, string: s.into(), parameters: p.to_vec() }
}

fn game(is2k3: bool) -> Game {
    let mut db = Database::default();
    db.system.ldb_id = if is2k3 { 2003 } else { 0 };
    db.system.party = vec![1];
    let mut a = Actor { id: 1, name: "Rin".into(), initial_level: 1, final_level: 50, exp_base: 30, exp_inflation: 30, ..Default::default() };
    a.parameters.setup(50);
    for l in 0..50 {
        a.parameters.maxhp[l] = 100;
        a.parameters.attack[l] = 40;
        a.parameters.defense[l] = 20;
        a.parameters.agility[l] = 30;
        a.parameters.spirit[l] = 10;
    }
    db.actors.push(a);
    db.items.push(Item { id: 1, name: "Tonic".into(), type_: 6, recover_hp: 30, ..Default::default() });
    db.enemies.push(Enemy { id: 1, name: "Slime".into(), max_hp: 50, attack: 30, defense: 8, agility: 20, ..Default::default() });
    db.troops.push(Troop { id: 1, members: vec![TroopMember { id: 1, enemy_id: 1, x: 100, y: 80, invisible: false }], ..Default::default() });
    db.states.push(State { id: 1, name: "Down".into(), restriction: 1, ..Default::default() });
    for i in 1..=10 {
        db.switches.push(Switch { id: i, ..Default::default() });
        db.variables.push(Variable { id: i, ..Default::default() });
    }
    let mut g = Game::new(Rc::new(db), Rc::new(TreeMap::default()), encoding_rs::SHIFT_JIS, 7);
    g.setup_new_game();
    g
}

fn run(g: &mut Game, list: Vec<EventCommand>) -> Interp {
    let mut it = Interp::new(true);
    it.push(list, 0, false);
    for _ in 0..50 {
        it.update(g, true);
        if !it.running() {
            break;
        }
    }
    it
}

#[test]
fn variables_branches_loops_and_labels() {
    let mut g = game(false);
    run(
        &mut g,
        vec![
            cmd(c::CONTROL_VARS, 0, "", &[0, 1, 1, 0, 0, 5, 0]),
            cmd(c::CONTROL_VARS, 0, "", &[1, 2, 3, 1, 1, 1, 0]),
            cmd(c::LOOP, 0, "", &[]),
            cmd(c::CONTROL_VARS, 1, "", &[0, 4, 4, 1, 0, 1, 0]),
            cmd(c::CONDITIONAL_BRANCH, 1, "", &[1, 4, 0, 3, 1]),
            cmd(c::BREAK_LOOP, 2, "", &[]),
            cmd(c::END_BRANCH, 1, "", &[]),
            cmd(c::END_LOOP, 0, "", &[]),
            cmd(c::JUMP_TO_LABEL, 0, "", &[1]),
            cmd(c::CONTROL_SWITCHES, 0, "", &[0, 9, 9, 0]),
            cmd(c::LABEL, 0, "", &[1]),
            cmd(c::CONDITIONAL_BRANCH, 0, "", &[0, 9, 0, 0, 0]),
            cmd(c::CONTROL_VARS, 1, "", &[0, 6, 6, 0, 0, 111, 0]),
            cmd(c::ELSE_BRANCH, 0, "", &[]),
            cmd(c::CONTROL_VARS, 1, "", &[0, 6, 6, 0, 0, 222, 0]),
            cmd(c::END_BRANCH, 0, "", &[]),
        ],
    );
    assert_eq!(g.var(1), 5);
    assert_eq!((g.var(2), g.var(3)), (5, 5));
    assert_eq!(g.var(4), 3, "loop breaks once var 4 reaches 3");
    assert!(!g.switch(9), "label jump skipped the switch");
    assert_eq!(g.var(6), 222, "else branch taken");
}

#[test]
fn choices_resume_the_selected_branch() {
    let mut g = game(false);
    let list = vec![
        cmd(c::SHOW_MESSAGE, 0, "Pick", &[]),
        cmd(c::SHOW_CHOICE, 0, "", &[2]),
        cmd(c::SHOW_CHOICE_OPTION, 0, "A", &[0]),
        cmd(c::CONTROL_VARS, 1, "", &[0, 1, 1, 0, 0, 10, 0]),
        cmd(c::SHOW_CHOICE_OPTION, 0, "B", &[1]),
        cmd(c::CONTROL_VARS, 1, "", &[0, 1, 1, 0, 0, 20, 0]),
        cmd(c::SHOW_CHOICE_END, 0, "", &[]),
    ];
    let mut it = Interp::new(true);
    it.push(list, 0, false);
    it.update(&mut g, true);
    let m = g.pending_message.take().expect("message");
    assert_eq!(m.lines, ["Pick"]);
    assert_eq!(m.choices, ["A", "B"]);
    // The message box consumed it; the player chose B.
    g.choice_result = Some(1);
    it.update(&mut g, true);
    assert_eq!(g.var(1), 20);
    assert!(!it.running());
}

#[test]
fn party_items_levels_and_messages() {
    let mut g = game(false);
    run(&mut g, vec![cmd(c::CHANGE_ITEMS, 0, "", &[0, 0, 1, 0, 3]), cmd(c::CHANGE_GOLD, 0, "", &[0, 0, 250]), cmd(c::CHANGE_LEVEL, 0, "", &[0, 0, 0, 0, 4, 0])]);
    assert_eq!(g.item_count(1), 3);
    assert_eq!(g.gold(), 250);
    assert_eq!(g.level(1), 5);
    assert!(g.exp(1) >= g.exp_for_level(1, 5));
    g.set_var(3, 42);
    assert_eq!(crysirror_rpg2k::message::expand(&g, "\\N[1] has \\V[3] and \\V[\\V[0]]"), "Rin has 42 and 0");
}

#[test]
fn battle_attack_damages_and_victory_rewards() {
    let mut g = game(false);
    assert!(g.start_battle(BattleArgs { troop: 1, ..Default::default() }));
    let mut hits = 0;
    for _ in 0..40 {
        let before = g.b_hp(B::Enemy(0));
        let o = g.execute_action(B::Actor(1), Act::Attack(B::Enemy(0)));
        if g.b_hp(B::Enemy(0)) < before {
            hits += 1;
            // atk 40 / 2 - def 8 / 4 = 18 before variance (+-20%, x3 critical).
            let d = before - g.b_hp(B::Enemy(0));
            assert!((14..=66).contains(&d) || g.b_hp(B::Enemy(0)) == 0, "damage {d}");
        }
        assert!(!o.lines.is_empty());
        if g.all_enemies_gone() {
            break;
        }
    }
    assert!(hits > 0 && g.all_enemies_gone());
    let lines = g.victory_rewards();
    assert!(lines.iter().any(|l| l.contains("Victory") || !l.is_empty()));
}
