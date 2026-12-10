// SPDX-License-Identifier: MPL-2.0
use super::{dword, fail, memory, null, state};
use anyhow::{Context, Result, bail};
use crysirror_ruby::{Dialect, Value, Vm};
use crysirror_win32::{
    environment::{Environment, NOT_FOUND},
    nls::cp932,
};

pub(in crate::bridge) enum EnvironmentSource {
    AppData,
    Win32,
    Ruby { bytes: Vec<u8>, binary: bool },
}

pub(in crate::bridge) fn initial_environment() -> Environment<EnvironmentSource> {
    let mut env = Environment::default();
    env.set(
        "LOCALAPPDATA".encode_utf16().collect(),
        Some((
            "LocalAppData".encode_utf16().collect(),
            EnvironmentSource::AppData,
        )),
    )
    .expect("valid initial guest environment");
    env
}

fn ruby_units(vm: &Vm, v: Value) -> Result<Vec<u16>> {
    let bytes = vm
        .str_bytes(v)
        .context("expected Ruby environment string")?;
    if !vm.str_binary(v)
        && let Ok(text) = std::str::from_utf8(bytes)
    {
        Ok(text.encode_utf16().collect())
    } else {
        Ok(cp932::decode(bytes))
    }
}

pub(super) fn invoke(vm: &mut Vm, name: &str, args: &[Value]) -> Result<Value> {
    let legacy = vm.dialect == Dialect::Ruby18;
    let wide = name.ends_with('W');
    let result = match (name, args) {
        ("__p__environ", []) => {
            return Ok(Value::Int(
                state(vm)?.crt_environment.environ_address().into(),
            ));
        }
        ("_get_initial_narrow_environment", []) => {
            return Ok(Value::Int(
                state(vm)?.crt_environment.initial_environment().into(),
            ));
        }
        ("_initialize_narrow_environment", []) => {
            let b = state(vm)?;
            let status = b.win32_heaps.process(&mut b.win32_memory).and_then(|h| {
                b.crt_environment.initialize(
                    &b.environment,
                    b.win32_heaps.get(h)?,
                    &mut b.win32_memory,
                )
            });
            return Ok(Value::Int(if status.is_ok() { 0 } else { -1 }));
        }
        ("ruby_read", [name]) => {
            let name = ruby_units(vm, *name)?;
            let b = state(vm)?;
            let Ok(entry) = b.environment.get(&name) else {
                return Ok(Value::Nil);
            };
            let (bytes, binary) = match &entry.source {
                EnvironmentSource::AppData => {
                    b.ensure_local_app_data()?;
                    (b"LocalAppData".to_vec(), false)
                }
                EnvironmentSource::Win32 if legacy => (cp932::encode(&entry.value), true),
                EnvironmentSource::Win32 => {
                    (String::from_utf16_lossy(&entry.value).into_bytes(), false)
                }
                EnvironmentSource::Ruby { bytes, binary } => (bytes.clone(), *binary),
            };
            let v = vm.str_new(&bytes);
            vm.str_set_binary(v, binary);
            return Ok(v);
        }
        ("ruby_write", [name, v]) => {
            let name = ruby_units(vm, *name)?;
            let value = if matches!(v, Value::Nil) {
                None
            } else {
                Some((
                    ruby_units(vm, *v)?,
                    EnvironmentSource::Ruby {
                        bytes: vm.str_bytes(*v).context("expected string")?.to_vec(),
                        binary: vm.str_binary(*v),
                    },
                ))
            };
            return Ok(if state(vm)?.environment.set(name, value).is_ok() {
                Value::True
            } else {
                Value::False
            });
        }
        ("SetEnvironmentVariableA" | "SetEnvironmentVariableW", [key, v]) => {
            if null(*key) {
                return fail(vm, NOT_FOUND);
            }
            let Some(key) = memory::units(vm, *key, wide) else {
                return fail(vm, 87);
            };
            let value = if null(*v) {
                None
            } else {
                let Some(words) = memory::units(vm, *v, wide) else {
                    return fail(vm, 87);
                };
                Some((words, EnvironmentSource::Win32))
            };
            state(vm)?.environment.set(key, value).map(|()| 1)
        }
        ("GetEnvironmentVariableA" | "GetEnvironmentVariableW", [key, out, capacity]) => {
            let capacity = dword(*capacity).context("expected environment buffer capacity")?;
            let Some(key) = memory::units(vm, *key, wide) else {
                return fail(vm, 87);
            };
            let b = state(vm)?;
            let Ok(entry) = b.environment.get(&key) else {
                return fail(vm, NOT_FOUND);
            };
            if matches!(entry.source, EnvironmentSource::AppData) {
                b.ensure_local_app_data()?
            }
            let mut bytes = if wide {
                entry
                    .value
                    .iter()
                    .copied()
                    .flat_map(u16::to_le_bytes)
                    .collect()
            } else {
                cp932::encode(&entry.value)
            };
            let width = if wide { 2 } else { 1 };
            let units = (bytes.len() / width) as u32;
            if capacity <= units {
                Ok(units + 1)
            } else {
                bytes.resize(bytes.len() + width, 0);
                if memory::store(vm, *out, &bytes) {
                    Ok(units)
                } else {
                    Err(87)
                }
            }
        }
        ("GetEnvironmentStrings" | "GetEnvironmentStringsW", []) => {
            let b = state(vm)?;
            if b.environment
                .get(&"LOCALAPPDATA".encode_utf16().collect::<Vec<_>>())
                .is_ok_and(|v| matches!(v.source, EnvironmentSource::AppData))
            {
                b.ensure_local_app_data()?
            }
            b.win32_heaps.process(&mut b.win32_memory).and_then(|h| {
                b.environment
                    .snapshot(b.win32_heaps.get(h)?, &mut b.win32_memory, wide)
            })
        }
        ("FreeEnvironmentStringsA" | "FreeEnvironmentStringsW", [p]) => {
            let ptr = if null(*p) {
                0
            } else {
                let Some(addr) = dword(*p) else {
                    return fail(vm, 87);
                };
                addr
            };
            let b = state(vm)?;
            b.win32_heaps
                .process(&mut b.win32_memory)
                .and_then(|h| b.environment.release(b.win32_heaps.get(h)?, ptr, wide))
                .map(|()| 1)
        }
        _ => bail!("invalid Win32 environment operation {name} or argument count"),
    };
    Ok(Value::Int(state(vm)?.wininet.result(result).into()))
}
