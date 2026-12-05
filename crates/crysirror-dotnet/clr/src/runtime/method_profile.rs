//! Optional per-method timing (`CRYSIRROR_CLR_METHOD_PROFILE=<file>`): each
//! interpreted frame accumulates its inclusive and self (minus callee
//! frames) wall time and call count by method; the table is written, sorted
//! by self time, when the domain is dropped. Disabled, it costs one branch
//! per frame push and pop.
use super::*;

pub(crate) struct MethodProfile {
    path: std::path::PathBuf,
    /// By method: (calls, inclusive ns, self ns).
    totals: HashMap<MethodHandle, (u64, u64, u64)>,
    names: HashMap<MethodHandle, String>,
}

/// Start time of a profiled frame and the time spent in its callees.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FrameMark {
    start: std::time::Instant,
    children: u64,
}

impl MethodProfile {
    pub(crate) fn from_env() -> Option<Box<Self>> {
        let path = std::env::var_os("CRYSIRROR_CLR_METHOD_PROFILE")?;
        Some(Box::new(Self { path: path.into(), totals: HashMap::default(), names: HashMap::default() }))
    }
}

impl Drop for MethodProfile {
    fn drop(&mut self) {
        let mut rows: Vec<_> = self.totals.iter().map(|(m, t)| (t.2, t.1, t.0, self.names.get(m).cloned().unwrap_or_default())).collect();
        rows.sort_by(|a, b| b.0.cmp(&a.0));
        let mut out = String::from("self_ms\tinclusive_ms\tcalls\tmethod\n");
        for (own, inclusive, calls, name) in rows {
            out.push_str(&format!("{:.3}\t{:.3}\t{calls}\t{name}\n", own as f64 / 1e6, inclusive as f64 / 1e6));
        }
        let _ = std::fs::write(&self.path, out);
    }
}

impl Runtime {
    #[inline]
    pub(crate) fn profile_mark(&self) -> Option<FrameMark> {
        self.method_profile.is_some().then(|| FrameMark { start: std::time::Instant::now(), children: 0 })
    }

    /// Account a finished frame and charge its time to the caller frame.
    #[cold]
    pub(crate) fn profile_finish(&mut self, method: &MethodHandle, mark: FrameMark) {
        let inclusive = mark.start.elapsed().as_nanos() as u64;
        if let Some(caller) = self.frames.last_mut().and_then(|f| f.profile.as_mut()) {
            caller.children += inclusive;
        }
        let name = if self.method_profile.as_ref().is_some_and(|p| p.names.contains_key(method)) {
            None
        } else {
            Some(self.assembly(method.assembly).ok().and_then(|a| {
                let m = a.method(method.token).ok()?;
                let owner = a.type_name(0x0200_0000 | (m.owner & 0x00ff_ffff)).unwrap_or_default();
                Some(format!("{owner}::{}", m.name))
            }).unwrap_or_default())
        };
        let Some(profile) = self.method_profile.as_mut() else { return };
        if let Some(name) = name {
            profile.names.insert(method.clone(), name);
        }
        let t = profile.totals.entry(method.clone()).or_default();
        t.0 += 1;
        t.1 += inclusive;
        t.2 += inclusive.saturating_sub(mark.children);
    }
}
