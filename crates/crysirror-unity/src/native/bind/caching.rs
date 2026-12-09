// SPDX-License-Identifier: MPL-2.0
//! `Caching` and `Cache`: the asset bundle cache list.
//!
//! This player does not store downloaded asset bundles, so every cache is
//! empty: no version is cached, cached-version queries return nothing and
//! clearing succeeds. The cache list itself (paths, read-only flags,
//! order, write target, expiration and space limits) is kept. The default
//! cache lives at the virtual path `C:/cache/UnityCache` beside
//! `Application.temporaryCachePath`. Expiration defaults to 150 days and the
//! space limit to `long.MaxValue`.
use super::on;
use crate::native::bind::extras::{get_field, put_fields};
use crate::native::math::{bool_arg, boolean};
use crate::native::{R, Shared, host, text};
use crysirror_dotnet::clr::{Runtime, Value};

struct Cache {
    handle: i32,
    path: String,
    readonly: bool,
    expiration: i32,
    max_space: i64,
}

struct State {
    caches: Vec<Cache>,
    writing: i32,
    next: i32,
    compression: bool,
}

const EXPIRATION: i32 = 150 * 24 * 60 * 60;

fn state() -> R<std::sync::MutexGuard<'static, State>> {
    static S: std::sync::OnceLock<std::sync::Mutex<State>> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        std::sync::Mutex::new(State {
            caches: vec![Cache { handle: 1, path: "C:/cache/UnityCache".into(), readonly: false, expiration: EXPIRATION, max_space: i64::MAX }],
            writing: 1,
            next: 2,
            compression: true,
        })
    })
    .lock()
    .map_err(|_| host("caching lock"))
}

fn put_cache(vm: &mut Runtime, out: &Value, handle: i32) -> R<()> {
    put_fields(vm, out, &[("m_Handle", Value::I32(handle))])
}

fn cache_handle(vm: &Runtime, v: &Value) -> R<i32> {
    get_field(vm, v, "m_Handle")?.as_i32()
}

fn with_cache<T>(handle: i32, f: impl FnOnce(&mut Cache) -> T) -> R<T> {
    let mut s = state()?;
    let c = s.caches.iter_mut().find(|c| c.handle == handle).ok_or_else(|| host("invalid Cache"))?;
    Ok(f(c))
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    const C: &str = "UnityEngine.Caching";
    const K: &str = "UnityEngine.Cache";
    on(vm, e, C, &["get_ready"], 0, true, |_, _, _| Ok(boolean(true)));
    on(vm, e, C, &["get_compressionEnabled"], 0, true, |_, _, _| Ok(boolean(state()?.compression)));
    on(vm, e, C, &["set_compressionEnabled"], 1, true, |_, _, a| { state()?.compression = bool_arg(&a[0])?; Ok(None) });
    on(vm, e, C, &["get_cacheCount"], 0, true, |_, _, _| Ok(Some(Value::I32(state()?.caches.len() as i32))));
    on(vm, e, C, &["get_defaultCache_Injected"], 1, true, |_, vm, a| { let h = state()?.caches.first().map_or(0, |c| c.handle); put_cache(vm, &a[0], h)?; Ok(None) });
    on(vm, e, C, &["get_currentCacheForWriting_Injected"], 1, true, |_, vm, a| { let h = state()?.writing; put_cache(vm, &a[0], h)?; Ok(None) });
    on(vm, e, C, &["set_currentCacheForWriting_Injected"], 1, true, |_, vm, a| {
        let h = cache_handle(vm, &a[0])?;
        let mut s = state()?;
        match s.caches.iter().find(|c| c.handle == h) {
            Some(c) if c.readonly => return Err(host("Caching.currentCacheForWriting: cache is read-only")),
            Some(_) => s.writing = h,
            None => return Err(host("Caching.currentCacheForWriting: invalid cache")),
        }
        Ok(None)
    });
    on(vm, e, C, &["GetCacheAt_Injected"], 2, true, |_, vm, a| {
        let i = a[0].as_i32()?;
        let h = state()?.caches.get(usize::try_from(i).map_err(|_| host("cache index out of range"))?).map(|c| c.handle).ok_or_else(|| host("cache index out of range"))?;
        put_cache(vm, &a[1], h)?;
        Ok(None)
    });
    on(vm, e, C, &["GetCacheByPath_Injected"], 2, true, |_, vm, a| {
        let path = text(vm, &a[0])?;
        let h = state()?.caches.iter().find(|c| c.path == path).map_or(0, |c| c.handle);
        put_cache(vm, &a[1], h)?;
        Ok(None)
    });
    on(vm, e, C, &["AddCache_Injected"], 3, true, |_, vm, a| {
        let path = text(vm, &a[0])?;
        let readonly = bool_arg(&a[1])?;
        let h = {
            let mut s = state()?;
            if s.caches.iter().any(|c| c.path == path) {
                return Err(host(format!("Caching.AddCache: {path} is already in the cache list")));
            }
            let h = s.next;
            s.next += 1;
            s.caches.push(Cache { handle: h, path, readonly, expiration: EXPIRATION, max_space: i64::MAX });
            h
        };
        put_cache(vm, &a[2], h)?;
        Ok(None)
    });
    // The default cache and the write target cannot be removed.
    on(vm, e, C, &["RemoveCache_Injected"], 1, true, |_, vm, a| {
        let h = cache_handle(vm, &a[0])?;
        let mut s = state()?;
        if s.caches.first().is_some_and(|c| c.handle == h) || s.writing == h {
            return Ok(boolean(false));
        }
        let before = s.caches.len();
        s.caches.retain(|c| c.handle != h);
        Ok(boolean(s.caches.len() != before))
    });
    for (name, after) in [("MoveCacheBefore_Injected", false), ("MoveCacheAfter_Injected", true)] {
        on(vm, e, C, &[name], 2, true, move |_, vm, a| {
            let (src, dst) = (cache_handle(vm, &a[0])?, cache_handle(vm, &a[1])?);
            let mut s = state()?;
            let from = s.caches.iter().position(|c| c.handle == src).ok_or_else(|| host("invalid source Cache"))?;
            let cache = s.caches.remove(from);
            let to = s.caches.iter().position(|c| c.handle == dst).ok_or_else(|| host("invalid destination Cache"))?;
            s.caches.insert(if after { to + 1 } else { to }, cache);
            Ok(None)
        });
    }
    on(vm, e, C, &["ClearCache"], 0, true, |_, _, _| Ok(boolean(true)));
    on(vm, e, C, &["ClearCache_Int"], 1, true, |_, _, _| Ok(boolean(true)));
    on(vm, e, C, &["ClearCachedVersionInternal_Injected"], 2, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, C, &["ClearCachedVersions_Injected"], 3, true, |_, _, _| Ok(boolean(true)));
    on(vm, e, C, &["IsVersionCached_Injected", "MarkAsUsed_Injected"], 3, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, C, &["GetCachedVersions"], 1, true, |e, vm, _| {
        let ty = e.managed_type(vm, "UnityEngine.Hash128")?;
        Ok(Some(Value::Object(vm.new_array(ty, Vec::new())?)))
    });
    on(vm, e, C, &["GetCachedVersionsInternal"], 2, true, |_, vm, a| {
        if let Value::Object(list) = a[1] {
            vm.list_assign(list, Vec::new())?;
        }
        Ok(None)
    });
    on(vm, e, C, &["get_index"], 0, true, |e, vm, _| {
        let ty = e.managed_type(vm, "UnityEngine.CacheIndex")?;
        Ok(Some(Value::Object(vm.new_array(ty, Vec::new())?)))
    });
    on(vm, e, C, &["get_spaceOccupied"], 0, true, |_, _, _| Ok(Some(Value::I64(0))));
    on(vm, e, C, &["get_spaceFree", "get_maximumAvailableDiskSpace"], 0, true, |_, _, _| {
        let s = state()?;
        Ok(Some(Value::I64(s.caches.iter().find(|c| c.handle == s.writing).map_or(i64::MAX, |c| c.max_space))))
    });
    on(vm, e, C, &["set_maximumAvailableDiskSpace"], 1, true, |_, _, a| {
        let v = a[0].as_i64()?;
        let h = state()?.writing;
        with_cache(h, |c| c.max_space = v)?;
        Ok(None)
    });
    on(vm, e, C, &["get_expirationDelay"], 0, true, |_, _, _| {
        let h = state()?.writing;
        Ok(Some(Value::I32(with_cache(h, |c| c.expiration)?)))
    });
    on(vm, e, C, &["set_expirationDelay"], 1, true, |_, _, a| {
        let v = a[0].as_i32()?;
        let h = state()?.writing;
        with_cache(h, |c| c.expiration = v)?;
        Ok(None)
    });

    // ---- Cache (by handle) ----
    on(vm, e, K, &["Cache_IsValid"], 1, true, |_, _, a| { let h = a[0].as_i32()?; Ok(boolean(state()?.caches.iter().any(|c| c.handle == h))) });
    on(vm, e, K, &["Cache_IsReady"], 1, true, |_, _, a| { let h = a[0].as_i32()?; Ok(boolean(state()?.caches.iter().any(|c| c.handle == h))) });
    on(vm, e, K, &["Cache_IsReadonly"], 1, true, |_, _, a| Ok(boolean(with_cache(a[0].as_i32()?, |c| c.readonly)?)));
    on(vm, e, K, &["Cache_GetPath"], 1, true, |e, vm, a| { let p = with_cache(a[0].as_i32()?, |c| c.path.clone())?; e.string(vm, &p) });
    on(vm, e, K, &["Cache_GetIndex"], 1, true, |_, _, a| {
        let h = a[0].as_i32()?;
        Ok(Some(Value::I32(state()?.caches.iter().position(|c| c.handle == h).map_or(-1, |i| i as i32))))
    });
    on(vm, e, K, &["Cache_GetCachingDiskSpaceUsed"], 1, true, |_, _, a| { with_cache(a[0].as_i32()?, |_| ())?; Ok(Some(Value::I64(0))) });
    on(vm, e, K, &["Cache_GetSpaceFree", "Cache_GetMaximumDiskSpaceAvailable"], 1, true, |_, _, a| Ok(Some(Value::I64(with_cache(a[0].as_i32()?, |c| c.max_space)?))));
    on(vm, e, K, &["Cache_SetMaximumDiskSpaceAvailable"], 2, true, |_, _, a| { let v = a[1].as_i64()?; with_cache(a[0].as_i32()?, |c| c.max_space = v)?; Ok(None) });
    on(vm, e, K, &["Cache_GetExpirationDelay"], 1, true, |_, _, a| Ok(Some(Value::I32(with_cache(a[0].as_i32()?, |c| c.expiration)?))));
    on(vm, e, K, &["Cache_SetExpirationDelay"], 2, true, |_, _, a| { let v = a[1].as_i32()?; with_cache(a[0].as_i32()?, |c| c.expiration = v)?; Ok(None) });
    on(vm, e, K, &["Cache_ClearCache"], 1, true, |_, _, a| Ok(boolean(state()?.caches.iter().any(|c| c.handle == a[0].as_i32().unwrap_or(0)))));
    on(vm, e, K, &["Cache_ClearCache_Expiration"], 2, true, |_, _, a| Ok(boolean(state()?.caches.iter().any(|c| c.handle == a[0].as_i32().unwrap_or(0)))));
}
