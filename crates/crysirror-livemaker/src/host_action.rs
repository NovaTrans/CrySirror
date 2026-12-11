//! Script-visible modal and desktop operations. A suspended expression resumes
//! once, after the owner has consumed its completion.
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{
        DesktopDialogFilter, DesktopDialogKind, DesktopPath, DesktopRequest, DesktopRequestJob,
        DesktopRequestState, DesktopResponse, EngineQuery, HostServices,
    },
    state::ClientId,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const ALERT: u32 = 0x4c4d;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    OpenUrl(String),
    Alert(String),
    Overwrite(String),
    InputMethod(Option<bool>),
    Folder(crysirror_core::service::DesktopSpecialFolder),
    Choose {
        kind: DesktopDialogKind,
        mask: String,
    },
}
pub enum Reply {
    Closed,
    Button(i32),
    InputMethod(bool),
    Selected(Option<String>),
}

enum Waiting {
    Alert,
    Desktop(Box<dyn DesktopRequestJob>),
}

#[derive(Default)]
pub struct Actions {
    waiting: Option<Waiting>,
    selected: BTreeMap<String, (DesktopPath, bool)>,
}

impl Actions {
    fn filters(mask: &str) -> Result<Vec<DesktopDialogFilter>> {
        if mask.is_empty() {
            return Ok(Vec::new());
        }
        let parts: Vec<_> = mask.split('|').collect();
        ensure!(
            parts.len() % 2 == 0,
            "file dialog filter needs label and pattern"
        );
        let mut result = Vec::new();
        for pair in parts.chunks_exact(2) {
            for pattern in pair[1].split(';') {
                let ext = pattern.trim().strip_prefix("*.").unwrap_or(pattern.trim());
                if ext == "*" {
                    return Ok(Vec::new());
                }
                result.push(DesktopDialogFilter {
                    label: pair[0].into(),
                    extension: ext.into(),
                });
            }
        }
        Ok(result)
    }

    pub fn poll(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        font: &str,
        action: Action,
    ) -> Result<Option<Reply>> {
        if self.waiting.is_none() {
            let request = match &action {
                Action::Alert(msg) | Action::Overwrite(msg) => {
                    let mut dialog = json!({"id":ALERT,"title":"","message":msg,"buttons":[{"id":1,"label":"OK"}],"default":1,"cancel":1,"font":font});
                    if matches!(action,Action::Overwrite(_)){
                        dialog["message"]=json!(format!("{msg} を上書きしますか？"));
                        dialog["buttons"]=json!([{"id":6,"label":"はい"},{"id":7,"label":"いいえ"},{"id":10,"label":"すべてはい"},{"id":9,"label":"すべていいえ"},{"id":2,"label":"キャンセル"}]);
                        dialog["default"]=json!(6);dialog["cancel"]=json!(2);
                    }
                    host.submit_engine(
                        client,
                        1,
                        &serde_json::to_vec(&json!({"ui":[{"op":"open_dialog","dialog":dialog}]}))?,
                    )?;
                    self.waiting = Some(Waiting::Alert);
                    return Ok(None);
                }
                Action::InputMethod(open)=>DesktopRequest::InputMethod{open:*open},
                Action::Folder(folder) => DesktopRequest::SpecialFolder{folder:*folder},
                Action::OpenUrl(url) => DesktopRequest::OpenUrl { url: url.clone() },
                Action::Choose { kind, mask } => DesktopRequest::FileDialog {
                    kind: *kind,
                    title: String::new(),
                    initial: None,
                    initial_special: None,
                    default_name: String::new(),
                    filters: Self::filters(mask)?,
                },
            };
            request.validate()?;
            let job=match host.begin_desktop_request(client,request){
                Ok(job)=>job,
                Err(crysirror_core::Error::Unsupported(_)) if matches!(action,Action::InputMethod(_))=>return Ok(Some(Reply::InputMethod(false))),
                Err(e)=>return Err(e.into()),
            };
            self.waiting = Some(Waiting::Desktop(job));
        }
        let reply = match self.waiting.as_mut().unwrap() {
            Waiting::Alert => {
                let events: Vec<Value> =
                    serde_json::from_slice(&host.query_engine(client, EngineQuery::DialogEvents)?)?;
                let Some(event)=events.iter().find(|e|e["kind"]=="dialog_result" && e["widget"]["id"].as_u64()==Some(u64::from(ALERT))) else {return Ok(None)};
                if matches!(action,Action::Overwrite(_)){
                    Reply::Button(event["value"].as_f64().context("dialog button missing")? as i32)
                }else{Reply::Closed}
            }
            Waiting::Desktop(job) => match job.poll()? {
                DesktopRequestState::Pending => return Ok(None),
                DesktopRequestState::Ready(DesktopResponse::InputMethod(observed))=>Reply::InputMethod(observed),
                DesktopRequestState::Ready(DesktopResponse::Opened) => Reply::Closed,
                DesktopRequestState::Ready(DesktopResponse::Selection(path) | DesktopResponse::SpecialFolder(path)) => {
                    let directory = matches!(
                        action,
                        Action::Folder(_) | Action::Choose {
                            kind: DesktopDialogKind::Folder,
                            ..
                        }
                    );
                    let path = path.map(|p| {
                        let drive = match p.mount {
                            Mount::Save => "S",
                            Mount::Asset => "G",
                            Mount::Cache => "T",
                        };
                        let mut guest = format!("{drive}:\\{}", p.relative.replace('/', "\\"));
                        if directory && !guest.ends_with('\\') {
                            guest.push('\\');
                        }
                        self.selected
                            .insert(guest.to_ascii_lowercase(), (p, directory));
                        guest
                    });
                    Reply::Selected(path)
                }
                _ => bail!("unexpected LiveMaker desktop response"),
            },
        };
        self.waiting = None;
        Ok(Some(reply))
    }

    pub fn directory(&self, key: &str) -> Option<DesktopPath> {
        self.selected.get(&key.to_ascii_lowercase()).and_then(|(path,dir)|dir.then(||path.clone()))
    }

    pub fn selected_path(&self, guest: &str) -> Option<VfsPath> {
        let normalized=guest.replace('/',"\\");
        let key=normalized.to_ascii_lowercase();
        if let Some((p, false)) = self.selected.get(&key) {
            return VfsPath::new(p.mount, &p.relative).ok();
        }
        for (prefix, (p, dir)) in self.selected.iter().rev() {
            if *dir && key.starts_with(prefix) {
                let rest=&normalized[prefix.len()..];
                let rest = VfsPath::new(p.mount, &rest.replace('\\', "/")).ok()?;
                let full = if p.relative.is_empty() {
                    rest.relative().into()
                } else {
                    format!("{}/{}", p.relative, rest.relative())
                };
                return VfsPath::new(p.mount, &full).ok();
            }
        }
        None
    }
}
