// SPDX-License-Identifier: MPL-2.0
//! The engine's scene stack and the `changeScene` semantics the frame driver
//! runs.
//!
//! The native records are 36 bytes at `[0x502FB4]+0x56FB8`: the scene type at
//! `+0`, and at `+0xC` the event command's type, zero when no command runs
//! (`0x402770` reads both once per frame and hands them to `ScriptCall_Move`;
//! `0x404C60` does the same for `ScriptCall_Draw`).
//!
//! `changeScene` (`0x403660`) resets the stack to one record — scene type at
//! `[edi+0x56FB8].type`, command zero at `[edi+0x56FC4]`, count
//! `[edi+0x57120]=1` (`0x403758..0x403773`) — and then calls
//! `ScriptCall_Enter(sceneType, -1)` through its dispatcher (`0x403809`). The
//! port has no in-load state (saves stay unread), so the `ScriptCall_Load`
//! branch (`0x403788`) is not reached and the stack reset is the whole of the
//! native change.

/// The title scene type (`SceneType.TITLE`, `scene\scene-title.js`).
pub const TITLE_SCENE: i32 = 0;

/// The battle-setup scene type (`SceneType.BATTLESETUP`). `SceneController.newGame`
/// (`0x438F80` → `0x416530`) resets the stack to this type on the start-map
/// branch and runs `0x46EF50(3, -1)`.
pub const BATTLE_SETUP_SCENE: i32 = 3;

/// The event scene type that marks a running event command (native `0x0A`).
pub const EVENT_SCENE: i32 = 0x0A;

/// One record of the engine's scene stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scene {
    /// Scene type (`+0x56FB8 + 0x0` in the native record).
    pub scene_type: i32,
    /// The event command's type (`+0x56FC4 + 0xC`), `None` when no command runs.
    pub command_type: Option<i32>,
}

/// `changeScene`: the stack resets to one `{scene_type, command: None}` record.
///
/// The caller then invokes `ScriptCall_Enter(scene_type, -1)`; the reset is
/// separable so a test can assert the stack without a script host.
pub fn change_scene(scenes: &mut Vec<Scene>, scene_type: i32) {
    scenes.clear();
    scenes.push(Scene {
        scene_type,
        command_type: None,
    });
}

/// The top record as the frame driver uses it: `(scene_type, commandType)`,
/// with `-1` for a record that runs no command (the native `ScriptCall_Move`
/// and `ScriptCall_Draw` argument for "no command").
pub fn frame_target(scenes: &[Scene]) -> Option<(i32, i32)> {
    scenes
        .last()
        .map(|scene| (scene.scene_type, scene.command_type.unwrap_or(-1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn change_scene_resets_to_a_single_title_record() {
        let mut scenes = vec![
            Scene {
                scene_type: EVENT_SCENE,
                command_type: Some(0),
            },
            Scene {
                scene_type: 3,
                command_type: None,
            },
        ];
        change_scene(&mut scenes, TITLE_SCENE);
        assert_eq!(
            scenes,
            vec![Scene {
                scene_type: 0,
                command_type: None
            }]
        );
        assert_eq!(frame_target(&scenes), Some((0, -1)));
        assert_eq!(frame_target(&[]), None);
    }
}
