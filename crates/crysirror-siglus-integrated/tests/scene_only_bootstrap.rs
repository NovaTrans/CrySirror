// Synthetic Gameexe and Scene.pck produced by the upstream 739cd34 test
// recovers_a_scene_key_when_gameexe_uses_only_the_fixed_table.
use crysirror_siglus_integrated::{decode_material, key_toml::KeyTomlConfig};

#[test]
fn resolves_scene_only_material_through_the_game_detector_entry_point() {
    let game = include_bytes!("scene-only-gameexe.fixture");
    let scene = include_bytes!("scene-only-pack.fixture");
    let expected = [
        0x36, 0x0F, 0xC9, 0x37, 0x2E, 0xBA, 0x09, 0xDC, 0xE4, 0x0D, 0xF2, 0x00, 0x23, 0xA3, 0x6E,
        0x94,
    ];
    let material = decode_material::resolve(game, scene, KeyTomlConfig::default()).unwrap();
    assert_eq!(material.exe_key16, Some(expected));
}
