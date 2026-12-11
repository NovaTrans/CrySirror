// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::bind::web;
use crysirror_core::service::{
    HttpMethod, HttpRequest, HttpRequestJob, HttpRequestState, HttpResponse,
};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value};
use std::time::{Duration, Instant};

fn run_request(
    e: &crate::native::Engine,
    vm: &mut Runtime,
    ty: &TypeHandle,
    req: &Value,
    begin: &mut dyn FnMut(HttpRequest) -> crysirror_core::Result<Box<dyn HttpRequestJob>>,
) -> Result<()> {
    let send = vm.find_method_by_signature(ty, "SendWebRequest", &[])?;
    let args = std::slice::from_ref(req);
    let op = vm.invoke(send, args)?.context("async operation")?;
    let _root = vm.root(op.as_object()?)?;
    let done = vm.find_method_by_signature(ty, "get_isDone", &[])?;
    let pool = crysirror_tasks::TaskPool::new("web-test", 1, 1)?;
    ensure!(
        vm.invoke(done.clone(), args)? == Some(Value::I32(0)),
        "request finished before polling"
    );
    let until = Instant::now() + Duration::from_secs(15);
    // The player also shares one worker between file/bundle/audio preparation.
    // Hold it through submission so that a local request must retry admission.
    let gate = pool.reserve()?;
    web::poll(e, vm, begin, &pool)?;
    if pool.stats().rejected != 0 {
        ensure!(vm.invoke(done.clone(), args)? == Some(Value::I32(0)), "busy worker failed the request");
    }
    drop(gate);
    loop {
        web::poll(e, vm, begin, &pool)?;
        if vm.invoke(done.clone(), args)? == Some(Value::I32(1)) {
            return Ok(());
        }
        ensure!(Instant::now() < until, "request deadline");
        std::thread::yield_now();
    }
}
#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE point to an installed game and isolated storage"]
fn installed_unity_web_request_reads_scoped_file() -> Result<()> {
    let (live, data) = super::installed_profiles::boot("web")?;
    let dir = data
        .file_name()
        .and_then(|s| s.to_str())
        .context("data directory")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let ty = e.managed_type(&vm, "UnityEngine.Networking.UnityWebRequest")?;
    let get = vm.find_method_by_signature(&ty, "Get", &[TypeHandle::builtin(14)])?;
    let url = Value::Object(vm.string(&format!("file:///C:/game/{dir}/app.info"))?);
    let req = vm.invoke(get, &[url])?.context("Get")?;
    let _root = vm.root(req.as_object()?)?;
    run_request(e, &mut vm, &ty, &req, &mut |_| {
        panic!("file URL escaped to HTTP transport")
    })?;
    let dh = vm.find_method_by_signature(&ty, "get_downloadHandler", &[])?;
    let handler = vm.invoke(dh, &[req.clone()])?.context("download handler")?;
    let handler_type = e.managed_type(&vm, "UnityEngine.Networking.DownloadHandler")?;
    let get_data = vm.find_method_by_signature(&handler_type, "get_data", &[])?;
    let array = vm.invoke(get_data, &[handler])?.context("response data")?;
    let bytes = vm
        .array_values(&array)?
        .iter()
        .map(|v| v.as_i32().map(|v| v as u8))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    ensure!(
        bytes == std::fs::read(data.join("app.info"))?,
        "response bytes differ from installed app.info"
    );
    let dispose = vm.find_method_by_signature(&ty, "Dispose", &[])?;
    vm.invoke(dispose, &[req])?;
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA, UNITY_QA_STATE and UNITY_QA_BUNDLE"]
fn installed_download_handler_publishes_asset_bundle_and_checks_crc() -> Result<()> {
    let (live, _) = super::installed_profiles::boot("web")?;
    let path = std::env::var("UNITY_QA_BUNDLE").context("asset-relative UNITY_QA_BUNDLE")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let ty = e.managed_type(&vm, "UnityEngine.Networking.UnityWebRequest")?;
    let builder = e
        .managed_type(&vm, "UnityEngine.Networking.UnityWebRequestAssetBundle")
        .unwrap_or_else(|_| ty.clone());
    let create = vm.find_method_by_signature(
        &builder,
        "GetAssetBundle",
        &[TypeHandle::builtin(14), TypeHandle::builtin(9)],
    )?;
    let dh = e.managed_type(&vm, "UnityEngine.Networking.DownloadHandlerAssetBundle")?;
    let handler = vm.find_method_by_signature(&ty, "get_downloadHandler", &[])?;
    let asset = vm.find_method_by_signature(&dh, "get_assetBundle", &[])?;
    let url = Value::Object(vm.string(&format!("file:///C:/game/{path}"))?);
    let _url_root = vm.root(url.as_object()?)?;
    let source = e.storage.open_asset(&crysirror_core::path::VfsPath::new(
        crysirror_core::path::Mount::Asset,
        &path,
    )?)?;
    let crc = crate::bundle::Bundle::open(source)?.content_crc()?;
    for valid in [false, true] {
        let req = vm
            .invoke(
                create.clone(),
                &[
                    url.clone(),
                    Value::I32(
                        (if valid {
                            crc
                        } else {
                            if crc == 1 { 2 } else { 1 }
                        }) as i32,
                    ),
                ],
            )?
            .context("asset bundle request")?;
        let _root = vm.root(req.as_object()?)?;
        run_request(e, &mut vm, &ty, &req, &mut |_| {
            panic!("file URL escaped storage")
        })?;
        let h = vm
            .invoke(handler.clone(), std::slice::from_ref(&req))?
            .context("download handler")?;
        let bundle = vm.invoke(asset.clone(), &[h])?.context("bundle property")?;
        ensure!(
            bundle.is_null() != valid,
            "wrong AssetBundle result (valid CRC {valid})"
        );
        if valid {
            let ab = e.managed_type(&vm, "UnityEngine.AssetBundle")?;
            let get_names = vm.find_method_by_signature(&ab, "GetAllAssetNames", &[])?;
            let names = vm.invoke(get_names, &[bundle])?.context("asset names")?;
            ensure!(
                !vm.array_values(&names)?.is_empty(),
                "downloaded AssetBundle contains no named assets"
            );
        }
    }
    Ok(())
}

struct NotFound(Option<HttpResponse>);
impl HttpRequestJob for NotFound {
    fn client(&self) -> ClientId {
        ClientId(1)
    }
    fn poll(&mut self) -> crysirror_core::Result<HttpRequestState> {
        Ok(HttpRequestState::Ready(
            self.0.take().expect("polled after delivery"),
        ))
    }
}

#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE; HTTP response is provided by an in-process fixture"]
fn installed_request_uses_scoped_http_and_exposes_protocol_failure() -> Result<()> {
    let (live, _) = super::installed_profiles::boot("web")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let ty = e.managed_type(&vm, "UnityEngine.Networking.UnityWebRequest")?;
    let get = vm.find_method_by_signature(&ty, "Get", &[TypeHandle::builtin(14)])?;
    let uri = "https://unity-fixture.invalid/asset";
    let input = Value::Object(vm.string(uri)?);
    let req = vm.invoke(get, &[input])?.context("GET")?;
    let _root = vm.root(req.as_object()?)?;
    let mut calls = 0;
    run_request(e, &mut vm, &ty, &req, &mut |r| {
        assert_eq!(r.url, uri);
        assert_eq!(r.method, HttpMethod::Get);
        calls += 1;
        Ok(Box::new(NotFound(Some(HttpResponse {
            status: 404,
            headers: vec![("content-type".into(), "text/plain".into())],
            body: b"missing".to_vec(),
        }))))
    })?;
    assert_eq!(calls, 1);
    for (name, expected) in [
        ("get_responseCode", Value::I64(404)),
        ("get_isHttpError", Value::I32(1)),
        ("get_downloadedBytes", Value::I64(7)),
        ("get_isNetworkError", Value::I32(0)),
    ] {
        let m = vm.find_method_by_signature(&ty, name, &[])?;
        ensure!(
            vm.invoke(m, std::slice::from_ref(&req))? == Some(expected),
            "{name}"
        );
    }
    Ok(())
}

/// DownloadHandlerTexture decodes a fetched PNG; DownloadHandlerFile writes
/// the body to a guest save file.
#[test]
#[ignore = "UNITY_MONO_DATA and UNITY_QA_STATE point to an installed 2019.4 game and isolated storage"]
fn installed_texture_and_file_download_handlers() -> Result<()> {
    let (live, _) = super::installed_profiles::boot("web-handlers")?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let surface = crysirror_image::ImageSurface { width: 3, height: 2, rgba: vec![255; 3 * 2 * 4] };
    let png = crysirror_image::encode_png_channels(&surface, crysirror_image::PngChannels::Rgba)?;
    let source = crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Save, "web/img.png")?;
    e.storage.write_atomic(&source, &png)?;
    let url = || -> String { "file:///C:/save/web/img.png".into() };
    // Texture.
    let tex_req_ty = e.managed_type(&vm, "UnityEngine.Networking.UnityWebRequestTexture")?;
    let get_texture = vm.find_method_by_signature(&tex_req_ty, "GetTexture", &[TypeHandle::builtin(14)])?;
    let u = Value::Object(vm.string(&url())?);
    let req = vm.invoke(get_texture, &[u])?.context("GetTexture")?;
    let _root = vm.root(req.as_object()?)?;
    let ty = e.managed_type(&vm, "UnityEngine.Networking.UnityWebRequest")?;
    run_request(e, &mut vm, &ty, &req, &mut |_| panic!("file URL escaped to HTTP transport"))?;
    let dh_ty = e.managed_type(&vm, "UnityEngine.Networking.DownloadHandlerTexture")?;
    let content = vm.find_method_by_signature(&dh_ty, "GetContent", &[ty.clone()])?;
    let texture = vm.invoke(content, &[req.clone()])?.context("texture")?;
    let tex_ty = e.managed_type(&vm, "UnityEngine.Texture")?;
    let width = vm.find_method_by_signature(&tex_ty, "get_width", &[])?;
    ensure!(vm.invoke(width, &[texture])? == Some(Value::I32(3)), "decoded texture width");
    // File.
    let file_ty = e.managed_type(&vm, "UnityEngine.Networking.DownloadHandlerFile")?;
    let handler = vm.new_object(&file_ty)?;
    let _h = vm.root(handler)?;
    let ctor = vm.find_method_by_signature(&file_ty, ".ctor", &[TypeHandle::builtin(14)])?;
    let target = Value::Object(vm.string("C:/save/web/copy.png")?);
    vm.invoke(ctor, &[Value::Object(handler), target])?;
    let get = vm.find_method_by_signature(&ty, "Get", &[TypeHandle::builtin(14)])?;
    let u = Value::Object(vm.string(&url())?);
    let req = vm.invoke(get, &[u])?.context("Get")?;
    let _r2 = vm.root(req.as_object()?)?;
    let set = vm.find_method_by_signature(&ty, "set_downloadHandler", &[e.managed_type(&vm, "UnityEngine.Networking.DownloadHandler")?])?;
    vm.invoke(set, &[req.clone(), Value::Object(handler)])?;
    run_request(e, &mut vm, &ty, &req, &mut |_| panic!("file URL escaped to HTTP transport"))?;
    let copy = crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Save, "web/copy.png")?;
    let reader = e.storage.open_read(&copy)?;
    ensure!(crysirror_resource::io::read_all(reader.as_ref(), 1 << 20)? == png, "written file differs");
    Ok(())
}
