// SPDX-License-Identifier: MPL-2.0
//! Substitution codes in texts (manual `06specialword`): `\v[n]`, `\v1[n]`
//! (spare group), `\s[n]`, `\self[n]`, `\cself[n]`, `\sys[n]`, `\sysS[n]`,
//! `\udb[a:b:c]`, `\cdb[…]`, `\sdb[…]` (two numbers: the datum name, one:
//! the type name). Codes nest (an inner code expands first, up to 100
//! levels). Display codes (`\f`, `\c`, `\i`, …) are left for the renderer;
//! `\\` stays escaped until rendering.
use crate::vars::{Scope, Vars, World};

const MAX_ROUNDS: usize = 100;

/// Expands the substitution codes of `text`.
pub fn expand_plain(vars: &Vars, w: &mut dyn World, text: &str, scope: Scope) -> String {
    let mut s = text.to_owned();
    for _ in 0..MAX_ROUNDS {
        match expand_once(vars, w, &s, scope) {
            Some(next) => s = next,
            None => break,
        }
    }
    s
}

/// Replaces the first innermost substitution code; `None` when none remain.
fn expand_once(vars: &Vars, w: &mut dyn World, s: &str, scope: Scope) -> Option<String> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' {
            i += 1;
            continue;
        }
        if b.get(i + 1) == Some(&b'\\') {
            i += 2;
            continue;
        }
        let rest = &s[i + 1..];
        let Some(open) = rest.find('[') else { return None };
        let name = &rest[..open];
        if !is_substitution(name) {
            i += 1;
            continue;
        }
        let body_start = i + 1 + open + 1;
        let Some(close) = s[body_start..].find(']') else { return None };
        let body = &s[body_start..body_start + close];
        if body.contains('[') {
            // Expand the inner code first.
            i = body_start;
            continue;
        }
        let value = substitute(vars, w, name, body, scope);
        let mut out = String::with_capacity(s.len());
        out.push_str(&s[..i]);
        out.push_str(&value);
        out.push_str(&s[body_start + close + 1..]);
        return Some(out);
    }
    None
}

fn is_substitution(name: &str) -> bool {
    matches!(name, "v" | "s" | "self" | "cself" | "sys" | "sysS" | "udb" | "cdb" | "sdb") || (name.len() == 2 && name.starts_with('v') && name.as_bytes()[1].is_ascii_digit())
}

fn number(s: &str) -> i32 {
    s.trim().parse().unwrap_or(0)
}

fn substitute(vars: &Vars, w: &mut dyn World, name: &str, body: &str, scope: Scope) -> String {
    match name {
        "v" => vars.get(w, 2_000_000 + number(body), scope).to_string(),
        "s" => vars.get_string(w, 3_000_000 + number(body), scope),
        "self" => vars.get(w, 1_100_000 + number(body), scope).to_string(),
        "cself" => {
            let i = number(body);
            if crate::vars::common_self_is_string(i as usize) {
                vars.get_string(w, 1_600_000 + i, scope)
            } else {
                vars.get(w, 1_600_000 + i, scope).to_string()
            }
        }
        "sys" => vars.get(w, 9_000_000 + number(body), scope).to_string(),
        "sysS" => vars.get_string(w, 9_900_000 + number(body), scope),
        "udb" | "cdb" | "sdb" => {
            let db = vars.db(match name {
                "udb" => crate::vars::DbKind::User,
                "cdb" => crate::vars::DbKind::Changeable,
                _ => crate::vars::DbKind::System,
            });
            let parts: Vec<i32> = body.split(':').map(number).collect();
            let at = |i: usize| parts.get(i).copied().unwrap_or(0).max(0) as usize;
            match parts.len() {
                1 => db.db.types.get(at(0)).map(|t| t.name.clone()).unwrap_or_default(),
                2 => db.db.types.get(at(0)).and_then(|t| t.data.get(at(1))).map(|d| d.name.clone()).unwrap_or_default(),
                _ => db.string(at(0), at(1), at(2)),
            }
        }
        _ => {
            // \vN[x]: spare group N.
            let group = (name.as_bytes()[1] - b'0') as i32;
            vars.get(w, 2_000_000 + 100_000 * group + number(body), scope).to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vars::EventRef;

    struct W;
    impl World for W {
        fn event_info(&self, _: EventRef, _: u32) -> i32 {
            0
        }
        fn set_event_info(&mut self, _: EventRef, _: u32, _: i32) {}
        fn event_graphic(&self, _: EventRef) -> String {
            String::new()
        }
        fn random(&mut self, _: i32) -> i32 {
            0
        }
    }

    #[test]
    fn codes_expand_innermost_first() {
        let mut v = Vars::default();
        v.normal = vec![vec![0; 20]; 10];
        v.strings = vec![String::new(); 5];
        v.normal[0][3] = 12;
        v.normal[0][12] = 7;
        v.normal[1][2] = 5;
        v.strings[1] = "名前".into();
        let s = Scope::default();
        assert_eq!(expand_plain(&v, &mut W, r"HP \v[3] / \v[\v[3]] \v1[2] \s[1] \\v[3]", s), r"HP 12 / 7 5 名前 \\v[3]");
        assert_eq!(expand_plain(&v, &mut W, r"\f[20]\c[2]ok", s), r"\f[20]\c[2]ok");
    }
}
