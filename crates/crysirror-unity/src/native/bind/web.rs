// SPDX-License-Identifier: MPL-2.0
//! Standalone UnityWebRequest. Guest file URLs use player storage; HTTP jobs
//! are admitted and polled by the owning client at the host frame boundary.
mod bindings;
mod handlers;
use super::{on, scenes::Operation};
use crate::native::{Engine, R, Shared, host, math::boolean, text};
use crysirror_core::{
    path::VfsPath,
    service::{HttpMethod, HttpRequest, HttpRequestJob, HttpRequestState, HttpResponse},
};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, value::ObjectData};
use crysirror_tasks::{Task, TaskPool};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, MutexGuard},
};
use url::Url;

const REQUEST: &str = "UnityEngine.Networking.UnityWebRequest";
const DOWNLOAD: &str = "UnityEngine.Networking.DownloadHandler";
const UPLOAD: &str = "UnityEngine.Networking.UploadHandler";
const BODY_LIMIT: u32 = 16 << 20;
const MAX_ACTIVE: usize = 64;
type BeginHttp<'a> = dyn FnMut(HttpRequest) -> crysirror_core::Result<Box<dyn HttpRequestJob>> + 'a;
const OK: i32 = 0;
const BAD_PROTOCOL: i32 = 3;
const BAD_URL: i32 = 4;
const CANNOT_CONNECT: i32 = 7;
const DENIED: i32 = 8;
const HTTP_ERROR: i32 = 9;
const READ_ERROR: i32 = 11;
const ABORTED: i32 = 16;

#[derive(Default)]
pub(crate) struct Requests {
    next: isize,
    requests: BTreeMap<isize, Request>,
    handlers: HashMap<isize, Handler>,
    callbacks: Vec<isize>,
}
impl Requests {
    fn allocate(&mut self) -> R<isize> {
        if self.requests.len() + self.handlers.len() >= 16384 {
            return Err(host("UnityWebRequest handle limit"));
        }
        self.next = self
            .next
            .checked_add(1)
            .ok_or_else(|| host("UnityWebRequest handle space exhausted"))?;
        Ok(self.next)
    }
    fn request_mut(&mut self, id: isize) -> R<&mut Request> {
        self.requests
            .get_mut(&id)
            .ok_or_else(|| host("released UnityWebRequest"))
    }
}
fn state(e: &Engine) -> R<MutexGuard<'_, Requests>> {
    e.web.try_lock().map_err(|_| host("UnityWebRequest lock"))
}
fn ptr(vm: &mut Runtime, v: &Value) -> R<isize> {
    match vm.get_field(v.as_object()?, "m_Ptr")? {
        Value::NativeInt(p) if p != 0 => Ok(p),
        _ => Err(host("disposed UnityWebRequest object")),
    }
}

/// What a download handler does with the body.
#[derive(Default)]
enum Sink {
    #[default]
    Buffer,
    /// DownloadHandlerTexture: decoded on request.
    Texture { readable: bool },
    /// DownloadHandlerAudioClip: decoded on request.
    Audio { stream: bool, compressed: bool },
    /// DownloadHandlerFile: written to the guest file when complete
    /// (removed again on an aborted request when asked).
    File { path: String, append: bool, remove_on_abort: bool },
    /// DownloadHandlerScript: the handler object's callbacks receive the
    /// body when complete.
    Script { object: crysirror_dotnet::clr::heap::RootedObject, buffer: Option<crysirror_dotnet::clr::heap::RootedObject> },
    /// CertificateHandler: TLS is validated by the host's HTTP service, so
    /// the managed validator is not consulted.
    Certificate,
}

#[derive(Default)]
struct Handler {
    sink: Sink,
    bytes: Arc<[u8]>,
    content_type: Option<String>,
    done: bool,
    upload: bool,
    released: bool,
    bundle_crc: Option<u32>,
    bundle: Option<crysirror_dotnet::clr::heap::RootedObject>,
}
struct Request {
    url: String,
    method: String,
    headers: Vec<(String, String)>,
    response_headers: Vec<(String, String)>,
    status: i64,
    error: i32,
    timeout: i32,
    /// UnityWebRequest.chunkedTransfer; the body is still sent with its
    /// length, which carries the same content to the server.
    chunked: bool,
    download: Option<isize>,
    upload: Option<isize>,
    /// Redirect limit, error suppression, `Expect: 100-continue` and the
    /// certificate handler as configured (redirects follow the host's
    /// HTTP policy).
    redirect_limit: i32,
    suppress_errors: bool,
    use_100_continue: bool,
    certificate: Option<isize>,
    uploaded: u64,
    downloaded: u64,
    phase: Phase,
    operation: Option<isize>,
}
enum Phase {
    Configuring,
    Queued,
    File(Task<HttpResponse>),
    DownloadedBundle(Arc<dyn crysirror_core::service::AssetReader>, VfsPath, u32),
    Bundle(Task<PreparedBundle>),
    Publishing,
    Http(Box<dyn HttpRequestJob>),
    Done,
}
impl Default for Request {
    fn default() -> Self {
        Self {
            url: String::new(),
            method: "GET".into(),
            headers: vec![],
            response_headers: vec![],
            status: 0,
            error: OK,
            timeout: 0,
            chunked: false,
            download: None,
            upload: None,
            redirect_limit: 32,
            suppress_errors: false,
            use_100_continue: true,
            certificate: None,
            uploaded: 0,
            downloaded: 0,
            phase: Phase::Configuring,
            operation: None,
        }
    }
}
fn file_guest(url: &Url) -> Result<String, i32> {
    if url
        .host_str()
        .is_some_and(|s| !s.eq_ignore_ascii_case("localhost"))
    {
        return Err(DENIED);
    }
    let path = percent_encoding::percent_decode_str(url.path())
        .decode_utf8()
        .map_err(|_| BAD_URL)?;
    let path = path.strip_prefix('/').ok_or(BAD_URL)?;
    if !path.get(..3).is_some_and(|s| s.eq_ignore_ascii_case("C:/")) {
        return Err(DENIED);
    }
    Ok(path.to_owned())
}
fn header<'a>(headers: &'a [(String, String)], key: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
}
struct PreparedBundle {
    bundle: crate::bundle::Bundle,
    size: u64,
    path: VfsPath,
}
fn prepare_bundle(
    source: Arc<dyn crysirror_core::service::AssetReader>,
    path: VfsPath,
    crc: u32,
    cancel: &crysirror_tasks::Cancellation,
) -> anyhow::Result<PreparedBundle> {
    let size = source.len()?;
    let bundle = crate::bundle::Bundle::open(source)?;
    anyhow::ensure!(
        crc == 0 || bundle.content_crc_checked(|| Ok(cancel.check()?))? == crc,
        "downloaded AssetBundle CRC mismatch"
    );
    Ok(PreparedBundle { bundle, size, path })
}

fn submit(
    e: &Engine,
    r: &mut Request,
    upload: Option<&Handler>,
    bundle_crc: Option<u32>,
    begin: &mut BeginHttp<'_>,
    pool: &TaskPool,
) -> Result<Phase, i32> {
    let url = Url::parse(&r.url).map_err(|_| BAD_URL)?;
    match url.scheme() {
        "file" => {
            if r.method != "GET" && r.method != "HEAD" {
                return Err(BAD_PROTOCOL);
            }
            let path = file_guest(&url)?;
            let permit = match pool.reserve() {
                Ok(permit) => permit,
                Err(e) if e.is::<crysirror_tasks::CapacityExceeded>() => return Ok(Phase::Queued),
                Err(_) => return Err(READ_ERROR),
            };
            let storage = e.storage.clone();
            let head = r.method == "HEAD";
            if let Some(crc) = bundle_crc {
                if head {
                    return Err(READ_ERROR);
                }
                return permit
                    .spawn(move |cancel| {
                        cancel.check()?;
                        let (m, rel) = crate::player_paths::scope_read(&*storage, &path)?;
                        let p = VfsPath::new(m, &rel)?;
                        let source = storage.open_read(&p)?;
                        let result = prepare_bundle(source, p, crc, &cancel)?;
                        cancel.check()?;
                        Ok(result)
                    })
                    .map(Phase::Bundle)
                    .map_err(|_| READ_ERROR);
            }
            let job = permit
                .spawn(move |cancel| {
                    let (m, rel) = crate::player_paths::scope_read(&*storage, &path)?;
                    let reader = storage.open_read(&VfsPath::new(m, &rel)?)?;
                    let len = reader.len()?;
                    let body = if head {
                        Vec::new()
                    } else {
                        crysirror_resource::io::read_all_checked(
                            reader.as_ref(),
                            u64::from(BODY_LIMIT),
                            &|| Ok(cancel.check()?),
                        )?
                    };
                    Ok(HttpResponse {
                        status: 0,
                        headers: vec![("Content-Length".into(), len.to_string())],
                        body,
                    })
                })
                .map_err(|_| READ_ERROR)?;
            Ok(Phase::File(job))
        }
        "https" | "http" => {
            let method = match r.method.as_str() {
                "GET" => HttpMethod::Get,
                "PUT" => HttpMethod::Put,
                "POST" => HttpMethod::Post,
                "DELETE" => HttpMethod::Delete,
                "HEAD" => HttpMethod::Head,
                _ => return Err(BAD_PROTOCOL),
            };
            let mut headers = r.headers.clone();
            if let Some(content_type) = upload.and_then(|u| u.content_type.as_ref())
                && header(&headers, "Content-Type").is_none()
            {
                headers.push(("Content-Type".into(), content_type.clone()))
            }
            let body = upload.map_or_else(Vec::new, |u| u.bytes.to_vec());
            let count = body.len() as u64;
            let job = begin(HttpRequest {
                url: r.url.clone(),
                method,
                headers,
                body,
                response_limit: 8 << 20,
                timeout_ms: if r.timeout > 0 {
                    (r.timeout as u32).min(60_000)
                } else {
                    60_000
                },
            })
            .map_err(|_| DENIED)?;
            r.uploaded = count;
            Ok(Phase::Http(job))
        }
        _ => Err(BAD_PROTOCOL),
    }
}

pub(crate) fn poll(
    e: &Engine,
    vm: &mut Runtime,
    begin: &mut BeginHttp<'_>,
    pool: &TaskPool,
) -> R<()> {
    let mut ready_bundles = Vec::new();
    let mut finished: Vec<(isize, bool)> = Vec::new();
    let mut store = state(e)?;
    let Requests {
        requests,
        handlers,
        callbacks,
        ..
    } = &mut *store;
    for (&key, r) in requests.iter_mut() {
        let bundle_crc = r
            .download
            .and_then(|id| handlers.get(&id))
            .and_then(|h| h.bundle_crc);
        let outcome = match &mut r.phase {
            Phase::Configuring | Phase::Done | Phase::Publishing => continue,
            Phase::Queued => {
                match submit(
                    e,
                    r,
                    r.upload.and_then(|id| handlers.get(&id)),
                    bundle_crc,
                    begin,
                    pool,
                ) {
                    Ok(phase) => {
                        r.phase = phase;
                        continue;
                    }
                    Err(code) => Err(code),
                }
            }
            Phase::File(job) => match job.try_take() {
                Ok(None) => continue,
                Ok(Some(data)) => Ok(data),
                Err(_) => Err(READ_ERROR),
            },
            Phase::Bundle(job) => match job.try_take() {
                Ok(None) => continue,
                Err(_) => Err(READ_ERROR),
                Ok(Some(prepared)) => {
                    ready_bundles.push((key, prepared));
                    r.phase = Phase::Publishing;
                    continue;
                }
            },
            Phase::Http(job) => match job.poll() {
                Ok(HttpRequestState::Pending) => continue,
                Ok(HttpRequestState::Ready(data)) if bundle_crc.is_some() && data.status < 400 => {
                    r.status = i64::from(data.status);
                    r.response_headers = data.headers;
                    let path = VfsPath::new(
                        crysirror_core::path::Mount::Asset,
                        &format!("downloaded/bundle-{key}"),
                    )
                    .map_err(|e| host(e.to_string()))?;
                    let source =
                        Arc::new(crysirror_core::service::MemoryAssetReader(data.body.into()));
                    let crc = bundle_crc.unwrap_or(0);
                    r.phase = Phase::DownloadedBundle(source, path, crc);
                    continue;
                }
                Ok(HttpRequestState::Ready(data)) => Ok(data),
                _ => Err(CANNOT_CONNECT),
            },
            Phase::DownloadedBundle(source, path, crc) => {
                match pool.reserve() {
                    Ok(permit) => {
                        let source = source.clone();
                        let path = path.clone();
                        let crc = *crc;
                        r.phase = Phase::Bundle(permit.spawn(move |cancel| {
                            cancel.check()?;
                            prepare_bundle(source, path, crc, &cancel)
                        }).map_err(crate::native::anyhow_err)?);
                        continue;
                    }
                    Err(e) if e.is::<crysirror_tasks::CapacityExceeded>() => continue,
                    Err(_) => Err(READ_ERROR),
                }
            }
        };
        let handler = r.download.and_then(|id| handlers.get_mut(&id));
        match outcome {
            Ok(response) => {
                r.status = i64::from(response.status);
                r.error = if r.status >= 400 { HTTP_ERROR } else { OK };
                if bundle_crc.is_none() || !response.body.is_empty() {
                    r.downloaded = response.body.len() as u64;
                }
                r.response_headers = response.headers;
                if let Some(h) = handler {
                    h.bytes = response.body.into();
                    h.content_type = header(&r.response_headers, "content-type").map(str::to_owned);
                    h.done = true;
                    if let Some(id) = r.download {
                        finished.push((id, r.error == OK));
                    }
                }
            }
            Err(code) => {
                r.error = code;
                if let Some(h) = handler {
                    h.done = true;
                    if let Some(id) = r.download {
                        finished.push((id, false));
                    }
                }
            }
        }
        r.phase = Phase::Done;
        if let Some(id) = r.operation.take() {
            callbacks.push(id)
        }
    }
    let completed = std::mem::take(callbacks);
    drop(store);
    for (id, ok) in finished {
        handlers::finish(e, vm, id, ok)?;
    }
    let mut completed = completed;
    for (key, prepared) in ready_bundles {
        // Wrapper construction can resolve types and allocate managed objects.
        // It must never run under the transport lock.
        let size = prepared.size;
        let wrapper = match super::assets::publish_bundle(e, vm, &prepared.path, prepared.bundle) {
            Ok(Some(obj)) => Some(vm.root(obj)?),
            Ok(None) => None,
            Err(err) => {
                e.warn(format!("AssetBundle download: {err}"));
                None
            }
        };
        let mut store = state(e)?;
        let Requests {
            requests, handlers, ..
        } = &mut *store;
        if let Some(r) = requests.get_mut(&key)
            && matches!(r.phase, Phase::Publishing)
        {
            r.error = if wrapper.is_some() { OK } else { READ_ERROR };
            r.downloaded = size;
            if let Some(h) = r.download.and_then(|id| handlers.get_mut(&id)) {
                h.bundle = wrapper;
                h.done = true;
            }
            r.phase = Phase::Done;
            if let Some(op) = r.operation.take() {
                completed.push(op);
            }
        }
    }
    for id in completed {
        e.complete_op(vm, id)?
    }
    Ok(())
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    bindings::install(vm, e);
    handlers::install(vm, e);
    handlers::install_kinds(vm, e);
    handlers::install_request_settings(vm, e);
}
