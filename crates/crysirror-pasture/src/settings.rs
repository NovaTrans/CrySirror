// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! The settings screen (design 08.19): the in-game command-bar slot 5
//! (`0x42a3aa` stores screen state `0x15`) and the title item 3 (title menu
//! state 4, `0x444095`). Update body RVA `0x2ec50`, draw body RVA `0x2f7a0`.
//!
//! Evidence (static read of the installed binary; the program is never
//! executed):
//!
//! * The screen edits four `system.dat` words: a two-state word at slot 1
//!   (`0xc4ceaa4`; the two radio buttons at RVA `0x2ec90`–`0x2edda` write 0 or
//!   1 and call the audio engine object's `+0x28`/`+0x2c` slots) and three
//!   volumes at slots 2–4 (`0xc4ceaa8 + 4 i`). Every change rewrites the whole
//!   1,044-byte blob (`0x414` bytes from `0xc4ceaa0`, RVA `0x2ed6f`–`0x2ed91`);
//!   the port keeps the same words in its live [`crate::data::SystemTable`] and
//!   never writes the read-only asset mount.
//! * The three volumes are the native gain words. Every voice creation reads
//!   the group's word and applies `word / 100` to the source voice's `+0x30`
//!   gain slot: the six audio objects `0xc4bbe00[0..6]` are created per play
//!   by `0x406fd0`, and objects 0/2/4 read `0xc4ceaa8`/`0xc4ceaac`/
//!   `0xc4ceab0` (`0x4070a0`–`0x4070e2`). The boot pass `0x440ed0` applies
//!   the same words to the six object pairs once the two data files are read
//!   (`0x440f98`–`0x440fed`), under a null-object guard. The settings entry
//!   itself (`0x42a3aa`) applies no gain: it only clears the screen object,
//!   because every gain is re-read at the next creation. The port therefore
//!   never submits a gain for a channel with no live voice; the words are
//!   read at each trigger play through [`gain_milli`] and a settings change
//!   updates only the live channels. Each feedback sample carries the word
//!   its native creation read: the reset sample precedes the 0x50 stores
//!   (`0x2f39e` < `0x2f3c2`, so it keeps the pre-reset se word), while the
//!   row (`0x2ef56`) and track (`0x2f175`) samples follow their word step.
//! * The three volumes are `0..=100` (`cmpl $0x64` at RVA `0x2efb9`/`0x2f3c2`):
//!   the `-`/`+` buttons step by 10 guarded to `0 < v` and `v < 100`
//!   (`0x2eeb8`/`0x2eecc`), the track maps the click x to
//!   `(x - 409) / 502 * 100` truncated and clamps (`0x2f13b`–`0x2f14f`), and
//!   each value drives the audio objects' `+0x30` gain slot as `value / 100`
//!   (`0x2efff`, `0x2f02e`; the pairs are the six channel objects
//!   `0xc4bbe00[0..6]`). Slider 1 (se) replays `sound\se\1.wav`
//!   (guarded site `0x2ef56`), slider 2 (voice) replays `sound\voice\1.wav`
//!   (`0x2ef9e`); slider 0 (bgm) has no sample.
//! * Reset writes `0x50` (80) into all three words and applies 0.8
//!   (`0x3f4ccccd`, RVA `0x2f3c2`–`0x2f425`). The bottom-left button is reset;
//!   the bottom-right button exists only in game mode (`cmpl $2, 0xc4bc2ec` at
//!   RVA `0x2f2ee`) and arms a confirmation flag (`0xc4bdf4c`, RVA `0x2f61c`).
//!   Confirming with the left button in game mode stores controller state 2
//!   and destination 0 (`0xc4bc2e4`/`0xc4bc2f0`, RVA `0x2f4e1`–`0x2f4f9`), the
//!   destination the controller's post-fade switch resolves to screen mode 1
//!   (title) with the title object cleared (`0x40818f`–`0x408206`): the native
//!   return-to-title path. In title mode the same confirmation only clears the
//!   title object (back to the menu).
//! * Right click or the close button `[1029,1067] x [102,140]` leaves the
//!   screen (`0x2f6ec`–`0x2f707`); a left close replays `sound\se\2.wav` (site
//!   `0x2f5f1`), a right close is silent.
//! * Geometry, one literal per edge (float RVAs in `.rdata`): radio centres
//!   `x = 647 + 247 i`, half-width 88 (`0x76d5c`/`0x76f38`/`0x76c0c`), band
//!   `y in [184, 222]` (`0x76cc4`/`0x76d24`); slider rows `y = 270 + 65 i`,
//!   half-height 20 (`0x76bc4`/`0x76d7c`/`0x76b30`), `-`/`+` at
//!   `x = 375/945`, half-width 20 (`0x76e10`/`0x76ed8`); track
//!   `x in [409, 911]` (`0x76e30`/`0x76ff0`); bottom buttons
//!   `x = 752 + 200 b`, half-width 96 (`0x76f9c`/`0x76cec`/`0x76c24`), band
//!   `y in [521, 591]` (`0x76ea4`/`0x76ef4`).
//! * The value text of each slider is drawn at `(836, 270 + 65 i - 20, 200,
//!   40)` in the face size 24 (`0x44518000`/`0x43480000`/`0x42200000`/
//!   `0x41c00000`, RVA `0x3060f`–`0x30678`) with the `BLACK` brush
//!   (`0x44c914`). The container art (`pic\menu\sys.tad` etc.) behind the
//!   controls is the known difference of this leaf (crate README).

use anyhow::{Context, Result, bail};
use crysirror_core::{
    service::HostServices,
    state::Rect,
};

use crate::{
    data::SystemTable,
    render::{NativeDraw, Scene, TextStyle, DATA_TEXT_COLOR},
    title::DataPointer,
};

/// Update body RVA (`0x42ec50` in objdump addresses).
pub const UPDATE_RVA: u32 = 0x2ec50;
/// Draw body RVA (`0x42f7a0`).
pub const DRAW_RVA: u32 = 0x2f7a0;
/// The value-text draw site of the draw body (`wsprintfW` at `0x430635`).
pub const VALUE_SITE: u32 = 0x30635;
/// `system.dat` slot of the two-state radio word (`0xc4ceaa4`).
pub const RADIO_SLOT: usize = 1;
/// First `system.dat` slot of the three volumes (`0xc4ceaa8`).
pub const VOLUME_SLOT: usize = 2;
/// The three volume words are the three native gain groups (`0xc4ceaa8`–
/// `0xc4ceab0`).
pub const VOLUME_WORDS: usize = 3;
/// The reset value (`0x50` @ RVA `0x2f3c2`).
pub const RESET_VALUE: u32 = 0x50;
/// The largest volume (`cmpl $0x64` @ RVA `0x2efb9`).
pub const VOLUME_MAX: u32 = 0x64;
/// One `-`/`+` step (`addl $-0xa`/`$0xa` @ RVA `0x2ef20`/`0x2ef2f`).
pub const VOLUME_STEP: u32 = 10;

/// Radio button centres (`x = 647 + 247 i`, `0x76f38`/`0x76d5c`).
pub const RADIO_X: i32 = 647;
/// Radio centre distance (`0x76d5c` = 247.0).
pub const RADIO_STEP: i32 = 247;
/// Radio half-width (`0x76c0c` = 88.0).
pub const RADIO_HALF: i32 = 88;
/// Radio band top (`0x76cc4` = 184.0).
pub const RADIO_TOP: i32 = 184;
/// Radio band bottom (`0x76d24` = 222.0).
pub const RADIO_BOTTOM: i32 = 222;

/// First slider row centre (`0x76d7c` = 270.0).
pub const SLIDER_Y: i32 = 270;
/// Distance between slider rows (`0x76bc4` = 65.0).
pub const SLIDER_STEP: i32 = 65;
/// Slider row half-height (`0x76b30` = 20.0).
pub const SLIDER_HALF: i32 = 20;
/// The `-` button centre (`0x76e10` = 375.0).
pub const SLIDER_MINUS_X: i32 = 375;
/// The `+` button centre (`0x76ed8` = 945.0).
pub const SLIDER_PLUS_X: i32 = 945;
/// Button half-width, both `-` and `+` (`0x76b30` = 20.0).
pub const SLIDER_BUTTON_HALF: i32 = 20;
/// Track left edge (`0x76e30` = 409.0).
pub const TRACK_LEFT: i32 = 409;
/// Track right edge (`0x76ff0` = 911.0).
pub const TRACK_RIGHT: i32 = 911;

/// First bottom button centre (`0x76f9c` = 752.0).
pub const BUTTON_X: i32 = 752;
/// Bottom button distance (`0x76cec` = 200.0).
pub const BUTTON_STEP: i32 = 200;
/// Bottom button half-width (`0x76c24` = 96.0).
pub const BUTTON_HALF: i32 = 96;
/// Bottom button band top (`0x76ea4` = 521.0).
pub const BUTTON_TOP: i32 = 521;
/// Bottom button band bottom (`0x76ef4` = 591.0).
pub const BUTTON_BOTTOM: i32 = 591;

/// Close button, the same quad the DATA screen uses (`0x477018`/`0x47704c`,
/// `0x476c34`/`0x476c80`, tested at RVA `0x2f571`).
pub const CLOSE_BOX: Rect = Rect {
    x: 1029,
    y: 102,
    width: 38,
    height: 38,
};

/// The value-text box x (`0x44518000` = 836.0) and width (`0x43480000` = 200.0).
pub const VALUE_X: i32 = 836;
/// Value box width.
pub const VALUE_WIDTH: u32 = 200;
/// Value box height (`0x42200000` = 40.0).
pub const VALUE_HEIGHT: u32 = 40;
/// Value box top offset from the slider row (`row - 20`).
pub const VALUE_TOP: i32 = 20;
/// Value face size (`0x41c00000` = 24.0).
pub const VALUE_SIZE_PX: u16 = 24;

/// Registered `se` site of the radio/volume feedback (`sound\se\1.wav`).
pub const SE_SITE: u32 = 0x2ed22;
/// Registered `se` site of a slider button press (`sound\se\1.wav`).
pub const SLIDER_SE_SITE: u32 = 0x2ef10;
/// Registered `se` site of a slider-row sample (`sound\se\1.wav`, guarded).
pub const SLIDER_ROW_SE_SITE: u32 = 0x2ef56;
/// Registered voice sample of the se/voice sliders (`sound\voice\1.wav`).
pub const SLIDER_VOICE_SITE: u32 = 0x2ef9e;
/// Registered `se` site of a slider track click (`0x2f175`, guarded se 1).
pub const TRACK_SE_SITE: u32 = 0x2f175;
/// Registered voice sample of a slider track click (`0x2f1d7`).
pub const TRACK_VOICE_SITE: u32 = 0x2f1d7;
/// Registered `se` site of the bottom buttons (`0x2f39e`, se 1).
pub const BUTTON_SE_SITE: u32 = 0x2f39e;
/// Registered `se` site of the confirmed return/close (`0x2f4cc`, se 1).
pub const CONFIRM_SE_SITE: u32 = 0x2f4cc;
/// Registered `se` site of the close button (`0x2f5f1`, se 2).
pub const CLOSE_SE_SITE: u32 = 0x2f5f1;
/// Registered `se` site of the cancelled confirmation (`0x2f656`, se 2).
pub const CANCEL_SE_SITE: u32 = 0x2f656;

/// Which screen the settings body runs under: the title (menu state 4) or the
/// game (screen state `0x15`). Only the game mode tests the bottom-right
/// button (`cmpl $2, 0xc4bc2ec` @ RVA `0x2f2ee`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsMode {
    /// Title entry: the confirmation only closes back to the title menu.
    Title,
    /// Game entry: a confirmed return asks for the title screen.
    Game,
}

/// What one update tick hands the adapter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SettingsUpdate {
    /// A word changed this tick; the caller re-applies the audio gains and
    /// records the words in the live `system.dat` table.
    pub changed: bool,
    /// The outcome of a completed button or the close box.
    pub outcome: Option<SettingsOutcome>,
    /// Whether the left press landed on a screen rectangle (the caller
    /// consumes it before the dialogue advance, like the DATA screen's).
    pub left_hit: bool,
    /// The `se` feedback site this tick fired, if any.
    pub se_site: Option<u32>,
    /// The voice sample site this tick fired, if any.
    pub voice_site: Option<u32>,
}

/// What a completed settings interaction hands to the adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsOutcome {
    /// The close box, a right click, or a confirmed title-mode exit: leave the
    /// screen (title side clears the title object, game side stores screen
    /// state 0).
    Close,
    /// Game mode confirmed the screen: the controller's destination 0
    /// (`0xc4bc2e4 = 2`/`0xc4bc2f0 = 0` @ RVA `0x2f4e1`) resolves to screen
    /// mode 1 with the title object cleared.
    ReturnTitle,
}

/// The gain word of native group `index` out of the live table: group 0 is
/// bgm (slot 2), 1 se (slot 3), 2 voice (slot 4).
///
/// The three groups are the even source-voice objects of `0xc4bbe00`: the
/// creation body `0x406fd0` reads object 0 from `0xc4ceaa8`, object 2 from
/// `0xc4ceaac` and object 4 from `0xc4ceab0` (`0x4070a0`–`0x4070e2`), and the
/// settings change path applies the word to the pairs (0,1)/(2,3)/(4,5).
/// A fourth group has no native word. The native never meets an absent word
/// (`system.dat` is read whole, `0x40f1b`), so the lookup fails by name
/// instead of defaulting one.
pub fn gain_word(table: &SystemTable, index: usize) -> Result<u32> {
    if index >= VOLUME_WORDS {
        bail!(
            "settings gain group {index} has no native SystemTable word: the three gain groups \
             are slots {VOLUME_SLOT}..{} (0xc4ceaa8/0xc4ceaac/0xc4ceab0, voice creation \
             0x406fd0)",
            VOLUME_SLOT + VOLUME_WORDS - 1
        );
    }
    table
        .word(VOLUME_SLOT + index)
        .with_context(|| format!("settings gain word {index}"))
}

/// One volume word as a shared-mixer gain (0..=1000 milli-units): the native
/// divides the word by 100 (the `0x476c30` = 100.0 divisor at `0x4070d3`,
/// `0x42f008`/`0x42f02e`, `0x42f244`, and the register-held 100.0 at
/// `0x42f222`/`0x440fb4`; reset writes the 0.8 literal `0x3f4ccccd`). A word
/// the screen never changed can lie outside `0..=100` (the native clamps only
/// on change) and the native converts it as a signed int, so e.g. `200` plays
/// at 2.0 and a high-bit word at a negative gain; the shared model accepts
/// only 0..=1000, so the port caps there and the trigger still plays. A
/// corrupt word is fixed by the next settings change, not by a play failure.
pub const fn word_gain_milli(word: u32) -> u16 {
    let capped = if word > VOLUME_MAX { VOLUME_MAX } else { word };
    (capped * 10) as u16
}

/// The shared-mixer gain of native group `index` from the live table: what a
/// trigger play and a settings change carry (`word / 100`).
pub fn gain_milli(table: &SystemTable, index: usize) -> Result<u16> {
    Ok(word_gain_milli(gain_word(table, index)?))
}

/// The settings screen object (`0xc4beba4` region plus the hover words
/// `0xc4bdf3c`–`0xc4bdf54`).
///
/// The words are the five `system.dat` slots the body edits; the port copies
/// them here for the tick and writes them back through [`Settings::write_words`]
/// so the live table stays the single truth.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    radio: u32,
    volumes: [u32; VOLUME_WORDS],
    /// Radio hover, 1-based (`0xc4bdf50`).
    radio_hover: u32,
    /// `-`/`+` hover, 1-based (`0xc4bdf44`).
    trim_hover: u32,
    /// Bottom button hover, 1-based (`0xc4bdf48`).
    button_hover: u32,
    /// Close-button hover (`0xc4bdf54`).
    close_hover: bool,
    /// Confirmation flag (`0xc4bdf4c`).
    confirm: bool,
}

impl Settings {
    /// Read the four words out of the live table, every hover cleared (the
    /// native entry arms clear `0xc4bdf3c`/`0xc4bdf4c`/`0xc4bdf50`/`0xc4bdf54`
    /// at `0x42a3c2`–`0x42a3da` and `0x44409a`–`0x4440c9`).
    pub fn from_table(table: &SystemTable) -> Result<Self> {
        Ok(Self {
            radio: table.word(RADIO_SLOT).context("settings radio word")?,
            volumes: [
                gain_word(table, 0)?,
                gain_word(table, 1)?,
                gain_word(table, 2)?,
            ],
            radio_hover: 0,
            trim_hover: 0,
            button_hover: 0,
            close_hover: false,
            confirm: false,
        })
    }

    /// The two-state word (`system.dat` slot 1).
    pub const fn radio(&self) -> u32 {
        self.radio
    }

    /// The three volume words (slots 2–4, bgm/se/voice).
    pub const fn volumes(&self) -> [u32; VOLUME_WORDS] {
        self.volumes
    }

    /// Write the four words back into the live table. The blob is the same
    /// `system.dat` array every other writer addresses; nothing is clamped
    /// here, because the update clamps on change and a table word the screen
    /// never touched is carried verbatim.
    pub fn write_words(&self, table: &mut SystemTable) -> Result<()> {
        table.set_word(RADIO_SLOT, self.radio)?;
        for (index, volume) in self.volumes.iter().enumerate() {
            table.set_word(VOLUME_SLOT + index, *volume)?;
        }
        Ok(())
    }

    /// The shared-mixer gain of one slider (0..=100 → 0..=1000 milli-units,
    /// see [`word_gain_milli`]). A table word the screen never changed can lie
    /// outside the domain, so the conversion caps at the shared model's 1000.
    pub fn gain_milli(&self, slider: usize) -> u16 {
        word_gain_milli(self.volumes[slider])
    }

    /// One update tick in the native order (RVA `0x2ec50`): radios, the three
    /// `-`/`+` button rows, the three tracks, the two bottom buttons, then the
    /// close box and the right-click fallback.
    pub fn update(&mut self, input: &DataPointer, mode: SettingsMode) -> SettingsUpdate {
        let mut update = SettingsUpdate::default();
        self.radio_hover = 0;
        self.trim_hover = 0;
        self.button_hover = 0;
        self.close_hover = false;

        // Section A: the two radio buttons write slot 1 (RVA 0x2ec90–0x2edda).
        for index in 0..2u32 {
            let centre = RADIO_X + RADIO_STEP * index as i32;
            if in_band(input.x, centre - RADIO_HALF, centre + RADIO_HALF)
                && in_band(input.y, RADIO_TOP, RADIO_BOTTOM)
            {
                self.radio_hover = index + 1;
                if input.left_pressed {
                    update.left_hit = true;
                    update.se_site = Some(SE_SITE);
                    if self.radio != index {
                        self.radio = index;
                        update.changed = true;
                    }
                }
            }
        }

        // Section B: three rows of `-`/`+` buttons stepping the volume words
        // (RVA 0x2ee30–0x2f0b8). Guard: `-` only above 0, `+` only below 100.
        for slider in 0..3usize {
            let row = SLIDER_Y + SLIDER_STEP * slider as i32;
            for (button, centre) in [SLIDER_MINUS_X, SLIDER_PLUS_X].into_iter().enumerate() {
                if in_band(input.x, centre - SLIDER_BUTTON_HALF, centre + SLIDER_BUTTON_HALF)
                    && in_band(input.y, row - SLIDER_HALF, row + SLIDER_HALF)
                {
                    self.trim_hover = (slider as u32) * 2 + button as u32 + 1;
                    let guard = if button == 0 {
                        self.volumes[slider] > 0
                    } else {
                        self.volumes[slider] < VOLUME_MAX
                    };
                    if !input.left_pressed || !guard {
                        continue;
                    }
                    update.left_hit = true;
                    update.se_site = Some(SLIDER_SE_SITE);
                    update.voice_site = (slider >= 1).then_some(SLIDER_VOICE_SITE);
                    if button == 0 {
                        self.volumes[slider] -= VOLUME_STEP;
                    } else {
                        self.volumes[slider] += VOLUME_STEP;
                    }
                    // Both feedback samples replay for sliders 1/2
                    // (0x2ef37–0x2ef9e): slider 1 an se 1, slider 2 a voice 1.
                    if slider == 1 {
                        update.se_site = Some(SLIDER_ROW_SE_SITE);
                        update.voice_site = None;
                    }
                    update.changed = true;
                }
            }
        }

        // Section C: the track maps the pointer x while the left button is held
        // (RVA 0x2f0d0–0x2f2c7; `(x - 409) / 502 * 100` truncated, clamped).
        for slider in 0..3usize {
            let row = SLIDER_Y + SLIDER_STEP * slider as i32;
            if input.left_down
                && in_band(input.x, TRACK_LEFT, TRACK_RIGHT)
                && in_band(input.y, row - SLIDER_HALF, row + SLIDER_HALF)
            {
                let value = track_value(input.x);
                if self.volumes[slider] != value {
                    self.volumes[slider] = value;
                    update.changed = true;
                    update.left_hit = true;
                    update.se_site = Some(TRACK_SE_SITE);
                    update.voice_site = (slider >= 1).then_some(TRACK_VOICE_SITE);
                }
            }
        }

        // Section D: the bottom buttons (RVA 0x2f2cd–0x2f6da). In title mode
        // only the left (reset) button is tested.
        for button in 0..2u32 {
            if button == 1 && mode != SettingsMode::Game {
                continue;
            }
            let centre = BUTTON_X + BUTTON_STEP * button as i32;
            if in_band(input.x, centre - BUTTON_HALF, centre + BUTTON_HALF)
                && in_band(input.y, BUTTON_TOP, BUTTON_BOTTOM)
            {
                self.button_hover = button + 1;
                if !input.left_pressed {
                    continue;
                }
                update.left_hit = true;
                if !self.confirm {
                    update.se_site = Some(BUTTON_SE_SITE);
                    if button == 0 {
                        // Reset: every volume to 0x50, applied as 0.8.
                        self.volumes = [RESET_VALUE; 3];
                        update.changed = true;
                    } else {
                        // Arm the confirmation (0x2f61c).
                        self.confirm = true;
                    }
                } else if button == 0 {
                    // Confirmed: game side returns to the title (destination
                    // 0); the title side clears the title object and closes.
                    update.se_site = Some(CONFIRM_SE_SITE);
                    self.confirm = false;
                    update.outcome = Some(match mode {
                        SettingsMode::Game => SettingsOutcome::ReturnTitle,
                        SettingsMode::Title => SettingsOutcome::Close,
                    });
                } else {
                    // Cancel the pending confirmation (0x2f635).
                    update.se_site = Some(CANCEL_SE_SITE);
                    self.confirm = false;
                }
            }
        }

        // The close box, in both states (RVA 0x2f571–0x2f5d6).
        if in_band(
            input.x,
            CLOSE_BOX.x,
            CLOSE_BOX.x + CLOSE_BOX.width as i32,
        ) && in_band(
            input.y,
            CLOSE_BOX.y,
            CLOSE_BOX.y + CLOSE_BOX.height as i32,
        ) {
            self.close_hover = true;
            if input.left_pressed {
                update.left_hit = true;
                update.se_site = Some(CLOSE_SE_SITE);
                update.outcome = Some(SettingsOutcome::Close);
                return update;
            }
        }

        // A right click leaves silently (RVA 0x2f6ec; the right path skips the
        // se replay).
        if input.right_pressed {
            update.outcome = Some(SettingsOutcome::Close);
            return update;
        }
        update
    }

    /// Queue the three volume values at the measured boxes (RVA `0x3060f`); the
    /// container art behind them is the known difference of this leaf.
    pub fn draw(
        &self,
        scene: &mut Scene,
        host: &mut dyn HostServices,
    ) -> Result<()> {
        for (slider, volume) in self.volumes.iter().enumerate() {
            let row = SLIDER_Y + SLIDER_STEP * slider as i32;
            scene.draw(
                host,
                &NativeDraw::DataText {
                    site: VALUE_SITE,
                    text: &volume.to_string(),
                    style: &TextStyle {
                        bounds: Rect {
                            x: VALUE_X,
                            y: row - VALUE_TOP,
                            width: VALUE_WIDTH,
                            height: VALUE_HEIGHT,
                        },
                        size_px: VALUE_SIZE_PX,
                        color: DATA_TEXT_COLOR,
                    },
                },
            )?;
        }
        Ok(())
    }
}

/// The track value of pointer `x`: `(x - 409) / 502 * 100`, truncated and
/// clamped to `0..=100` (RVA `0x2f13b`–`0x2f14f`).
pub fn track_value(x: i32) -> u32 {
    let raw = ((x - TRACK_LEFT) as f32 / (TRACK_RIGHT - TRACK_LEFT) as f32 * 100.0).trunc();
    if raw < 0.0 {
        return 0;
    }
    if raw > VOLUME_MAX as f32 {
        return VOLUME_MAX;
    }
    raw as u32
}

/// Inclusive band test, the native `comiss`/`jb` pair.
const fn in_band(value: i32, low: i32, high: i32) -> bool {
    value >= low && value <= high
}
