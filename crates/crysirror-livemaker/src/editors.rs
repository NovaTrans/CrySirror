// SPDX-License-Identifier: MPL-2.0
//! The Windows edit and memo controls use the host's retained text editor.
//! A script write or replacement widget is published once. Text typed in an
//! existing widget is observed before the chart runs, preserving its caret.
use crate::{
    adapter::color,
    lsb::Kind,
    props::p,
    vm::{Input, Machine, Object},
};
use anyhow::{Context, Result};
use crysirror_core::{
    service::{EngineQuery, HostServices},
    state::ClientId,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct Editors {
    specs: BTreeMap<u32, Value>,
    focused: Option<u32>,
}

fn spec(o: &Object, rect: [i32; 4], rank: usize, font: &str) -> Value {
    let memo = o.kind == Kind::MemoNew;
    json!({"id":o.serial,"kind":"text_field","rect":rect,"z":rank,
        "text":o.str(p::TEXT).replace("\r\n","\n"),"multiline":memo,
        "read_only":o.flag(p::READONLY,false),"enabled":!o.flag(p::PAUSED,false),
        "font":font,"text_size":o.int(p::FONTHEIGHT,16).clamp(4,256),
        "text_color":color(o.int(p::FONTCOLOR,0),255),"color":color(o.int(p::COLOR,0xffffff),255)})
}

impl Editors {
    pub fn read(
        &mut self,
        h: &mut dyn HostServices,
        client: ClientId,
        m: &mut Machine,
        input: &Input,
    ) -> Result<()> {
        let mut focused = None;
        for (&id, spec) in &mut self.specs {
            let v: Value =
                serde_json::from_slice(&h.query_engine(client, EngineQuery::UiWidget(id))?)?;
            let text = v["text"]
                .as_str()
                .context("LiveMaker retained text field disappeared")?;
            if spec["text"].as_str() != Some(text) {
                m.set_editor_text(id, text);
                spec["text"] = json!(text);
            }
            let state: Value =
                serde_json::from_slice(&h.query_engine(client, EngineQuery::UiInteraction(id))?)?;
            if state["focused"] == true {
                focused = Some(id);
            }
        }
        if self.focused != focused {
            m.editor_focus(self.focused, focused);
        }
        self.focused = focused;
        if let Some(id) = focused {
            m.editor_keys(id, input);
        }
        Ok(())
    }

    pub fn publish(
        &mut self,
        h: &mut dyn HostServices,
        client: ClientId,
        m: &Machine,
        font: &str,
    ) -> Result<()> {
        if self.specs.is_empty() && !m.objects.values().any(|o| matches!(o.kind, Kind::EditNew | Kind::MemoNew)) {
            return Ok(());
        }
        let mut specs = BTreeMap::new();
        for (rank, o) in m.draw_order(m.primary).into_iter().enumerate() {
            if !matches!(o.kind, Kind::EditNew | Kind::MemoNew) || m.shown(o).is_none() {
                continue;
            }
            let (x, y) = m.origin(o);
            if o.width() > 0 && o.height() > 0 {
                specs.insert(o.serial, spec(o, [x, y, o.width(), o.height()], rank, font));
            }
        }
        let mut ops = Vec::new();
        for id in self.specs.keys().filter(|k| !specs.contains_key(k)) {
            ops.push(json!({"op":"remove","id":id}));
        }
        for (&id, spec) in &specs {
            if self.specs.get(&id) != Some(spec) {
                ops.push(json!({"op":"put","widget":spec}));
            }
        }
        let target = m.editor_requested_focus();
        if let Some(id) = target.filter(|id| specs.get(id).is_some_and(|s| s["enabled"] == true)) {
            if self.focused != Some(id) {
                ops.push(json!({"op":"focus","id":id}));
            }
        } else if let Some(id) = self.focused.filter(|id| specs.contains_key(id)) {
            ops.push(json!({"op":"blur","id":id}));
        }
        if !ops.is_empty() {
            h.submit_engine(client, 1, &serde_json::to_vec(&json!({"ui":ops}))?)?;
        }
        self.specs = specs;
        Ok(())
    }
}
