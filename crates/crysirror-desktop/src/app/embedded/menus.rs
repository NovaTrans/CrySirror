// SPDX-License-Identifier: MPL-2.0
//! Opt-in native presentation of engine menu bars. The session worker owns UI.
use crysirror_scene::ui::{UiSystem, menu::MenuSpec};
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct Menus {
    requested: bool,
    revision: u64,
    bars: Vec<(u32, MenuSpec)>,
    pending: Option<(u32, u32, u32)>,
}

impl Menus {
    pub fn snapshot(&mut self, known: u64) -> Value {
        self.requested = true;
        if self.revision == known {
            return json!({"revision": known});
        }
        json!({"revision":self.revision, "bars": self.bars.iter().map(|(owner,spec)|
            json!({"owner":owner,"bar":spec.id,"items":spec.items})).collect::<Vec<_>>()})
    }

    pub fn enqueue(&mut self, revision: u64, owner: u32, bar: u32, item: u32) -> bool {
        if revision != self.revision
            || self.pending.is_some()
            || !self.bars.iter().any(|(o, b)| *o == owner && b.id == bar)
        {
            return false;
        }
        self.pending = Some((owner, bar, item));
        true
    }

    pub fn cancel(&mut self) {
        self.pending = None;
    }

    pub fn sync(&mut self, ui: &mut UiSystem) {
        if !self.requested {
            return;
        }
        // A menu may have been removed, replaced or disabled while presented.
        if let Some((owner, bar, item)) = self.pending.take() {
            let previous = self
                .bars
                .iter()
                .find(|(o, s)| *o == owner && s.id == bar)
                .map(|(_, s)| s);
            if previous.is_some() && ui.menus.get(owner, bar) == previous {
                if let Err(e) = ui.activate_menu_item(owner, bar, item) {
                    log::debug!("native menu selection rejected: {e}");
                }
            }
        }
        ui.menus.set_native_bars(true);
        if !ui
            .menus
            .bars()
            .eq(self.bars.iter().map(|(owner, s)| (*owner, s)))
        {
            self.bars = ui
                .menus
                .bars()
                .map(|(owner, s)| (owner, s.clone()))
                .collect();
            self.revision = self.revision.wrapping_add(1).max(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bar() -> MenuSpec {
        serde_json::from_value(json!({"id":7,"rect":[0,0,640,24],"font":"default","items":[
        {"id":1,"label":"View","children":[
            {"id":2,"label":"Small","radio":true,"group":1,"checked":true},
            {"id":3,"label":"Large","radio":true,"group":1},
            {"id":4,"label":"Disabled","enabled":false},
            {"id":5,"label":"Hidden","visible":false}
        ]}]}))
        .unwrap()
    }

    #[test]
    fn embedded_menu_preserves_owner_radio_and_context_popups() {
        let mut state = Menus::default();
        let mut ui = UiSystem::default();
        ui.menus.put(1, bar()).unwrap();
        ui.menus.put(2, bar()).unwrap();
        ui.menus
            .put(
                3,
                MenuSpec {
                    context: true,
                    ..bar()
                },
            )
            .unwrap();
        state.sync(&mut ui);
        assert!(!ui.menus.native_bars());
        state.snapshot(0);
        state.sync(&mut ui);
        assert!(ui.menus.native_bars());
        let value = state.snapshot(0);
        assert_eq!(value["bars"].as_array().unwrap().len(), 2);
        assert!(state.snapshot(1).get("bars").is_none());
        for id in [1, 4, 5] {
            assert!(state.enqueue(1, 2, 7, id));
            state.sync(&mut ui);
            assert!(ui.drain_events(2, None).is_empty());
        }
        assert!(state.enqueue(1, 2, 7, 3));
        state.sync(&mut ui);
        let events = ui.drain_events(2, None);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].widget.id, 3);
        assert_eq!(events[0].menu_bar, Some(7));
        assert!(ui.drain_events(1, None).is_empty());
        assert!(ui.menus.get(1, 7).unwrap().items[0].children[0].checked);
        assert!(ui.menus.get(2, 7).unwrap().items[0].children[1].checked);
        assert!(!state.enqueue(1, 2, 7, 2));
        assert!(state.enqueue(2, 2, 7, 2));
        ui.menus.remove(2, 7).unwrap();
        state.sync(&mut ui);
        assert!(ui.drain_events(2, None).is_empty());
        assert_eq!(state.snapshot(2)["bars"].as_array().unwrap().len(), 1);
    }
}
