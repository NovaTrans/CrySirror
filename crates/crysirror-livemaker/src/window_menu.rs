// SPDX-License-Identifier: MPL-2.0
//! The runtime's window menu bar (built at 0x1BDBB8): 終了 (Exit) and
//! 画面切替 (Full Screen); English captions "Exit"/"Full Screen" outside a
//! Japanese system (0xD270C). Exit asks "Do you want to exit %s?" with
//! Yes/No (0x1C0674, MB_YESNO, title = project name) and closes on Yes;
//! Full Screen toggles the window mode (0x1C061C).
//!
//! Host mapping: the bar is the shared retained menu inside the canvas. The
//! original hides it in full screen and shows it while the pointer is at the
//! top edge; that rule is used in both modes so the bar never covers the
//! game (a windowed native menu bar sits outside the client area).
use anyhow::{Context, Result};
use crysirror_core::{
    service::{EngineQuery, HostServices},
    state::ClientId,
};
use serde_json::json;

const MENU: u32 = 0x4C4D;
const EXIT: u32 = 1;
const FULL_SCREEN: u32 = 2;
const DIALOG: u32 = 0x4C4E;
const ROW: f32 = 22.0;
const YES: u32 = 6;
const NO: u32 = 7;

#[derive(Default)]
pub struct WindowMenu {
    installed: bool,
    visible: bool,
    confirming: bool,
}

pub enum Command {
    Close,
    ToggleFullScreen,
}

impl WindowMenu {
    fn spec(&self, canvas: [u32; 2], font: &str, visible: bool) -> serde_json::Value {
        json!({"id":MENU,"rect":[0.0,0.0,canvas[0] as f32,ROW],"font":font,"text_size":14,"cell_width":96.0,"row_height":ROW,
            "visible":visible,"items":[{"id":EXIT,"label":"終了"},{"id":FULL_SCREEN,"label":"画面切替"}]})
    }

    /// Show the bar while the pointer is at the top edge; report commands.
    pub fn tick(&mut self, h: &mut dyn HostServices, client: ClientId, canvas: [u32; 2], font: &str, title: &str, pointer: [i32; 2]) -> Result<Option<Command>> {
        let inside = pointer[0] >= 0 && (pointer[0] as u32) < canvas[0] && pointer[1] >= 0;
        // Shown at the top edge; stays while the pointer is over the bar or
        // its two-row dropdown.
        let reach = if self.visible { ROW * 3.0 } else { ROW };
        let want = inside && (pointer[1] as f32) < reach;
        if !self.installed || want != self.visible {
            let visible = want;
            h.submit_engine(client, 1, &serde_json::to_vec(&json!({"ui":[{"op":"set_menu","menu":self.spec(canvas, font, visible)}]}))?)?;
            self.installed = true;
            self.visible = visible;
        }
        if self.confirming {
            let events: Vec<serde_json::Value> = serde_json::from_slice(&h.query_engine(client, EngineQuery::DialogEvents)?)?;
            for e in events.iter().filter(|e| e["kind"] == "dialog_result" && e["widget"]["id"].as_u64() == Some(u64::from(DIALOG))) {
                self.confirming = false;
                if e["value"].as_f64() == Some(f64::from(YES)) {
                    return Ok(Some(Command::Close));
                }
            }
            return Ok(None);
        }
        let events: Vec<serde_json::Value> = serde_json::from_slice(&h.query_engine(client, EngineQuery::MenuEvents)?)?;
        for e in events.into_iter().filter(|e| e["menu_bar"].as_u64() == Some(u64::from(MENU))) {
            match e["widget"]["id"].as_u64().unwrap_or(0) as u32 {
                EXIT => {
                    let dialog = Self::dialog(title, font);
                    h.submit_engine(client, 1, &serde_json::to_vec(&json!({"ui":[{"op":"open_dialog","dialog":dialog}]}))?)
                        .context("LiveMaker exit confirmation")?;
                    self.confirming = true;
                }
                FULL_SCREEN => return Ok(Some(Command::ToggleFullScreen)),
                _ => {}
            }
        }
        Ok(None)
    }

    fn dialog(title: &str, font: &str) -> serde_json::Value {
        json!({"id":DIALOG,"title":title,"message":format!("Do you want to exit {title}?"),
            "buttons":[{"id":YES,"label":"はい"},{"id":NO,"label":"いいえ"}],"default":YES,"cancel":NO,"font":font})
    }

    pub fn modal(&self) -> bool {
        self.confirming
    }
    /// The pointer is over the shown bar (its clicks are not the game's).
    pub fn covers(&self, pointer: [i32; 2]) -> bool {
        self.visible && pointer[1] >= 0 && (pointer[1] as f32) < ROW * 3.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_and_dialog_match_the_shared_ui_schema() {
        let m: crysirror_scene::ui::menu::MenuSpec = serde_json::from_value(WindowMenu::default().spec([960, 540], "font", true)).unwrap();
        m.validate().unwrap();
        assert_eq!(m.items.len(), 2);
        let d: crysirror_scene::ui::dialog::DialogSpec = serde_json::from_value(WindowMenu::dialog("死月妖花", "font")).unwrap();
        d.validate().unwrap();
    }
}
