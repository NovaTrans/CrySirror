// SPDX-License-Identifier: MPL-2.0
//! `ShaderVariantCollection` (class 200) over its serialized `m_Shaders`
//! map: shader PPtr -> `variants` set of (`keywords`, `passType`). Keyword
//! lists compare as sets and are stored sorted and space-separated. Shaders
//! added from scripts are recorded by instance id. Whether the shader
//! actually has the variant is not checked.
use super::{material, on, props};
use crate::managed::{self, Fields};
use crate::native::math::boolean;
use crate::native::{Engine, R, Shared, loader, text};
use crate::PPtr;
use crysirror_dotnet::clr::{Runtime, Value};

const SVC: &str = "UnityEngine.ShaderVariantCollection";
const CLASS: i32 = 200;

fn keywords(vm: &Runtime, v: &Value) -> R<String> {
    let mut list = Vec::new();
    if !v.is_null() {
        for k in vm.array_values(v)? {
            if !k.is_null() {
                list.extend(text(vm, &k)?.split_whitespace().map(str::to_owned));
            }
        }
    }
    list.sort();
    list.dedup();
    Ok(list.join(" "))
}

fn normalized(s: &str) -> String {
    let mut list: Vec<&str> = s.split_whitespace().collect();
    list.sort_unstable();
    list.dedup();
    list.join(" ")
}

fn shaders(f: &Fields) -> Vec<managed::Value> {
    match f.get("m_Shaders") {
        Some(managed::Value::Array(v)) => v.clone(),
        _ => Vec::new(),
    }
}

/// The index of `shader`'s entry, resolving serialized PPtrs.
fn entry(e: &Engine, vm: &mut Runtime, rows: &[managed::Value], file: Option<usize>, shader: i32) -> R<Option<usize>> {
    for (i, row) in rows.iter().enumerate() {
        let managed::Value::Struct(row) = row else { continue };
        let Some(p) = row.pptr("first") else { continue };
        let id = if p.file_id == props::INSTANCE_FILE {
            Some(p.path_id as i32)
        } else if let (Some(f), false) = (file, p.path_id == 0) {
            let v = loader::load_pptr(e, vm, f, p)?;
            e.world()?.try_id(&v)
        } else {
            None
        };
        if id == Some(shader) {
            return Ok(Some(i));
        }
    }
    Ok(None)
}

fn variants(row: &managed::Value) -> Vec<managed::Value> {
    match row {
        managed::Value::Struct(r) => match props::field(r, "second.variants") {
            Some(managed::Value::Array(v)) => v.clone(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

fn matches(v: &managed::Value, keys: &str, pass: i64) -> bool {
    let managed::Value::Struct(v) = v else { return false };
    v.int("passType") == Some(pass) && v.string("keywords").is_some_and(|k| normalized(k) == keys)
}

/// 0 = contains, 1 = add, 2 = remove.
fn variant_op(e: &Engine, vm: &mut Runtime, a: &[Value], op: u8) -> R<Option<Value>> {
    let id = e.world()?.id(&a[0])?;
    let Some(shader) = e.world()?.try_id(&a[1]) else { return Ok(boolean(false)) };
    let pass = i64::from(a[2].as_i32()?);
    let keys = keywords(vm, &a[3])?;
    let (f, file) = props::component_fields(e, id)?;
    let mut rows = shaders(&f);
    let index = entry(e, vm, &rows, file, shader)?;
    let mut list = index.map(|i| variants(&rows[i])).unwrap_or_default();
    let found = list.iter().position(|v| matches(v, &keys, pass));
    let changed = match (op, found) {
        (0, _) => return Ok(boolean(found.is_some())),
        (1, None) => {
            list.push(managed::Value::Struct(Fields(vec![
                ("keywords".to_owned(), managed::Value::String(keys)),
                ("passType".to_owned(), managed::Value::Int(pass)),
            ])));
            true
        }
        (2, Some(i)) => {
            list.remove(i);
            true
        }
        _ => false,
    };
    if changed {
        let second = managed::Value::Struct(Fields(vec![("variants".to_owned(), managed::Value::Array(list))]));
        match index {
            Some(i) => {
                if let managed::Value::Struct(r) = &mut rows[i] {
                    props::set_field(r, "second", second);
                }
            }
            None => rows.push(managed::Value::Struct(Fields(vec![
                ("first".to_owned(), managed::Value::PPtr(PPtr { file_id: props::INSTANCE_FILE, path_id: i64::from(shader) })),
                ("second".to_owned(), second),
            ]))),
        }
        props::update_fields(e, id, |f| props::set_field(f, "m_Shaders", managed::Value::Array(rows)))?;
    }
    Ok(boolean(changed))
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, SVC, &["Internal_Create"], 1, true, |e, vm, a| {
        let fields = Fields(vec![("m_Shaders".to_owned(), managed::Value::Array(Vec::new()))]);
        material::new_asset(e, vm, a[0].as_object()?, CLASS, "", fields)?;
        Ok(None)
    });
    on(vm, e, SVC, &["get_shaderCount"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(props::with_fields(e, id, |f, _| shaders(f).len() as i32)?)))
    });
    on(vm, e, SVC, &["get_variantCount"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(props::with_fields(e, id, |f, _| shaders(f).iter().map(|r| variants(r).len() as i32).sum())?)))
    });
    on(vm, e, SVC, &["ContainsVariant", "ContainsInternal"], 3, false, |e, vm, a| variant_op(e, vm, a, 0));
    on(vm, e, SVC, &["AddVariant", "AddInternal"], 3, false, |e, vm, a| variant_op(e, vm, a, 1));
    on(vm, e, SVC, &["RemoveVariant", "RemoveInternal"], 3, false, |e, vm, a| variant_op(e, vm, a, 2));
    on(vm, e, SVC, &["Clear"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        props::update_fields(e, id, |f| props::set_field(f, "m_Shaders", managed::Value::Array(Vec::new())))?;
        Ok(None)
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn keyword_lists_compare_as_sets() {
        assert_eq!(super::normalized("B  A A"), "A B");
    }
}
