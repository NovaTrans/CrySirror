// SPDX-License-Identifier: MPL-2.0
use super::*;

fn make(e: &Engine, h: Handler) -> R<Option<Value>> {
    let mut s = state(e)?;
    let id = s.allocate()?;
    s.handlers.insert(id, h);
    Ok(Some(Value::NativeInt(id)))
}
fn bytes(vm: &mut Runtime, data: &[u8]) -> R<Value> {
    let ty = TypeHandle::builtin(5);
    vm.heap
        .check_array_allocation_for_type(&ty, data.len(), 1, &Value::I32(0))?;
    Ok(Value::Object(vm.new_array(
        ty,
        data.iter().map(|x| Value::I32(i32::from(*x))).collect(),
    )?))
}
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(
        vm,
        e,
        "UnityEngine.Networking.DownloadHandlerBuffer",
        &["Create"],
        1,
        true,
        |e, _, _| make(e, Handler::default()),
    );
    const BUNDLE: &str = "UnityEngine.Networking.DownloadHandlerAssetBundle";
    on(vm, e, BUNDLE, &["Create"], 3, true, |e, _, a| {
        make(
            e,
            Handler {
                bundle_crc: Some(a[2].as_i32()? as u32),
                ..Default::default()
            },
        )
    });
    on(vm, e, BUNDLE, &["get_assetBundle"], 0, false, |e, vm, a| {
        let id = ptr(vm, &a[0])?;
        let s = state(e)?;
        let h = s
            .handlers
            .get(&id)
            .ok_or_else(|| host("disposed asset bundle handler"))?;
        Ok(Some(
            h.bundle
                .as_ref()
                .map_or(Value::Null, |o| Value::Object(o.object())),
        ))
    });
    const RAW: &str = "UnityEngine.Networking.UploadHandlerRaw";
    on(vm, e, RAW, &["Create"], 2, true, |e, vm, a| {
        let payload = if a[1].is_null() {
            vec![]
        } else {
            let ObjectData::Array {
                element_type,
                elements,
                ..
            } = vm.heap.get(a[1].as_object()?)?
            else {
                return Err(host("UploadHandlerRaw requires byte[]"));
            };
            if element_type != &TypeHandle::builtin(5) || elements.len() > BODY_LIMIT as usize {
                return Err(host("unsupported upload buffer type or size"));
            }
            elements
                .iter()
                .map(|v| v.as_i32().map(|b| b as u8))
                .collect::<R<Vec<_>>>()?
        };
        make(
            e,
            Handler {
                bytes: payload.into(),
                upload: true,
                ..Default::default()
            },
        )
    });
    for ty in [UPLOAD, DOWNLOAD] {
        on(vm, e, ty, &["Release"], 0, false, |e, vm, a| {
            let id = ptr(vm, &a[0])?;
            let mut s = state(e)?;
            if let Some(h) = s.handlers.get_mut(&id) {
                h.released = true
            }
            s.prune_handlers();
            Ok(None)
        });
    }
    for (ty, name, static_) in [
        (DOWNLOAD, "InternalGetByteArray", true),
        (RAW, "InternalGetData", false),
    ] {
        on(
            vm,
            e,
            ty,
            &[name],
            usize::from(static_),
            static_,
            |e, vm, a| {
                let id = ptr(vm, &a[0])?;
                let data = state(e)?
                    .handlers
                    .get(&id)
                    .ok_or_else(|| host("disposed handler"))?
                    .bytes
                    .clone();
                Ok(Some(bytes(vm, &data)?))
            },
        );
    }
    on(vm, e, DOWNLOAD, &["IsDone"], 0, false, |e, vm, a| {
        let id = ptr(vm, &a[0])?;
        Ok(boolean(
            state(e)?
                .handlers
                .get(&id)
                .ok_or_else(|| host("disposed handler"))?
                .done,
        ))
    });
    for ty in [RAW, UPLOAD, DOWNLOAD] {
        let getter = if ty == DOWNLOAD {
            "GetContentType"
        } else {
            "InternalGetContentType"
        };
        on(vm, e, ty, &[getter], 0, false, |e, vm, a| {
            let id = ptr(vm, &a[0])?;
            let content = state(e)?
                .handlers
                .get(&id)
                .ok_or_else(|| host("disposed handler"))?
                .content_type
                .clone();
            match content {
                Some(s) => e.string(vm, &s),
                None => Ok(Some(Value::Null)),
            }
        });
        if ty != DOWNLOAD {
            on(
                vm,
                e,
                ty,
                &["InternalSetContentType"],
                1,
                false,
                |e, vm, a| {
                    let id = ptr(vm, &a[0])?;
                    let value = text(vm, &a[1])?;
                    state(e)?
                        .handlers
                        .get_mut(&id)
                        .ok_or_else(|| host("disposed upload handler"))?
                        .content_type = Some(value);
                    Ok(None)
                },
            );
        }
    }
}
