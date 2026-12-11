// Regression fixtures from sena-rs at 5ea58b0.
use crysirror_softpal::native_vm::{
    Engine, EngineConfig,
    scene::FrameScene,
    sprite::{PalVec3, SpriteSystem},
};

#[test]
fn crossfade_inherits_mode_eleven_in_software_and_deferred_scenes() {
    use crysirror_softpal::native_vm::scene::{DrawCommand, rasterize_scene_rgba};
    use crysirror_softpal::native_vm::sprite::{PalColor, PalRenderMode, PalVec3};
    use std::time::Duration;

    for gpu in [false, true] {
        let mut engine = Engine::new(EngineConfig::default()).unwrap();
        engine.set_host_gpu_renderer(gpu);
        let sprites = engine.sprites_mut();
        sprites.set_registered_profile(true);
        let mode_setter = sprites
            .create_rgba_sprite(1, 1, vec![255; 4], PalVec3::new(4, 0, 0), -1, "mode setter")
            .unwrap();
        assert!(sprites.set_render_mode(mode_setter, PalRenderMode::new(11)));
        let old = sprites
            .create_rgba_sprite(1, 1, vec![255, 0, 0, 128], PalVec3::default(), 0, "old")
            .unwrap();
        let new = sprites
            .create_rgba_sprite(1, 1, vec![0, 255, 0, 128], PalVec3::default(), 0, "new")
            .unwrap();
        sprites.set_color(old, PalColor(0xff00_0000));
        sprites.set_color(new, PalColor(0xff00_0000));
        let transition = sprites.create_transition_handle();
        assert!(sprites.set_transition(transition, 1, Some(new), Some(old), 1, 0, 100));

        let scene = engine
            .update_with_delta(Duration::from_millis(50))
            .unwrap()
            .scene;
        let DrawCommand::Sprite(fade) = &scene.commands[1] else {
            panic!("expected the combined transition draw");
        };
        assert_eq!(
            fade.effective_blend_state()
                .pipeline_index(fade.render_mode),
            11
        );
        // The inherited state disables tint and replaces the destination even
        // though both source pixels are partially transparent.
        assert_eq!(&rasterize_scene_rgba(&scene)[..4], &[128, 128, 0, 255]);
    }
}

#[test]
fn sprite_transition_blends_coverage_before_drawing_over_the_background() {
    let mut sprites = SpriteSystem::new();
    let old = sprites
        .create_rgba_sprite(
            2,
            1,
            [255, 0, 0, 255].repeat(2),
            PalVec3::default(),
            0,
            "old",
        )
        .unwrap();
    let new = sprites
        .create_rgba_sprite(
            2,
            1,
            [0, 255, 0, 255].repeat(2),
            PalVec3::new(1, 0, 0),
            0,
            "new",
        )
        .unwrap();
    let transition = sprites.create_transition_handle();
    assert!(sprites.set_transition(transition, 1, Some(new), Some(old), 1, 0, 100));
    sprites.advance_transitions(50, false);

    let mut scene = FrameScene::boot().with_logical_size(3, 1);
    scene.clear_color = [0.0, 0.0, 1.0, 1.0];
    scene.commands = sprites.transition_commands(&mut scene, 1, [0, 0]);
    assert_eq!(
        crysirror_softpal::native_vm::scene::rasterize_scene_rgba(&scene),
        [128, 0, 127, 255, 128, 127, 0, 255, 0, 127, 128, 255],
    );
}
