// SPDX-License-Identifier: MPL-2.0
use std::{fs, path::PathBuf};
use unity_clr::{Runtime, TypeHandle, Value};

#[test]
#[ignore = "set UNITY_DATA to Koikatsu Sunshine's data directory; requires mcs for managed callback probes"]
fn original_resource_manager_cache_and_delegate_dispatch() -> Result<(), Box<dyn std::error::Error>>
{
    let data = PathBuf::from(std::env::var_os("UNITY_DATA").ok_or("UNITY_DATA")?).join("Managed");
    let dir = std::env::temp_dir().join(format!(
        "crysirror-list-probe-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    fs::create_dir(&dir)?;
    fs::write(
        dir.join("Probe.cs"),
        r#"
using System;
using System.Collections.Generic;
public static class Probe {
    static int count;
    public static Action<int> First() {return A;}
    public static Action<int> Second() {return B;}
    static void A(int x) {count=count*10+x;}
    static void B(int x) {count=count*10+x+1;}
    public static int Read() {return count;}
    public static int ValueOf(LinkedListNode<int> node) {return node.Value;}
}"#,
    )?;
    assert!(
        std::process::Command::new("mcs")
            .args(["-target:library", "-out:Probe.dll", "Probe.cs"])
            .current_dir(&dir)
            .status()?
            .success()
    );
    let mut vm = Runtime::with_game_config(Default::default());
    for dll in ["mscorlib.dll", "UnityEngine.CoreModule.dll"] {
        vm.load_assembly(&fs::read(data.join(dll))?)?;
    }
    let res = vm.load_assembly(&fs::read(data.join("Unity.ResourceManager.dll"))?)?;
    let probe = vm.load_assembly(&fs::read(dir.join("Probe.dll"))?)?;
    let call =
        |vm: &mut Runtime, ty, name, n, args: &[Value]| -> unity_clr::Result<Option<Value>> {
            let mut m = vm.find_method(res, ty, name, n)?;
            m.type_args = vec![TypeHandle::builtin(8)].into();
            vm.invoke(m, args)
        };
    let cache = "UnityEngine.ResourceManagement.Util.LinkedListNodeCache`1";
    let mut cty = vm.find_type(res, cache)?;
    cty.generic_args.push(TypeHandle::builtin(8));
    let object = Value::Object(vm.new_object(&cty)?);
    let args = std::slice::from_ref(&object);
    call(&mut vm, cache, ".ctor", 0, args)?;
    let first = call(
        &mut vm,
        cache,
        "Acquire",
        1,
        &[object.clone(), Value::I32(14)],
    )?
    .ok_or("node")?;
    call(
        &mut vm,
        cache,
        "Release",
        1,
        &[object.clone(), first.clone()],
    )?;
    assert_eq!(
        call(&mut vm, cache, "get_CachedNodeCount", 0, args)?,
        Some(Value::I32(1))
    );
    let reused = call(
        &mut vm,
        cache,
        "Acquire",
        1,
        &[object.clone(), Value::I32(23)],
    )?
    .ok_or("node")?;
    assert_eq!(first, reused);
    assert_eq!(
        vm.invoke_static(probe, "Probe", "ValueOf", &[reused])?,
        Some(Value::I32(23))
    );
    assert_eq!(
        call(&mut vm, cache, "get_CachedNodeCount", 0, args)?,
        Some(Value::I32(0))
    );

    let list = "DelegateList`1";
    let handlers = call(&mut vm, list, "CreateWithGlobalCache", 0, &[])?.ok_or("list")?;
    let a = vm
        .invoke_static(probe, "Probe", "First", &[])?
        .ok_or("first")?;
    let b = vm
        .invoke_static(probe, "Probe", "Second", &[])?
        .ok_or("second")?;
    call(&mut vm, list, "Add", 1, &[handlers.clone(), a.clone()])?;
    call(&mut vm, list, "Add", 1, &[handlers.clone(), b])?;
    assert_eq!(
        call(
            &mut vm,
            list,
            "get_Count",
            0,
            std::slice::from_ref(&handlers)
        )?,
        Some(Value::I32(2))
    );
    call(
        &mut vm,
        list,
        "Invoke",
        1,
        &[handlers.clone(), Value::I32(2)],
    )?;
    assert_eq!(
        vm.invoke_static(probe, "Probe", "Read", &[])?,
        Some(Value::I32(23))
    );
    call(&mut vm, list, "Remove", 1, &[handlers.clone(), a])?;
    call(
        &mut vm,
        list,
        "Invoke",
        1,
        &[handlers.clone(), Value::I32(4)],
    )?;
    assert_eq!(
        vm.invoke_static(probe, "Probe", "Read", &[])?,
        Some(Value::I32(235))
    );
    call(&mut vm, list, "Clear", 0, std::slice::from_ref(&handlers))?;
    assert_eq!(
        call(
            &mut vm,
            list,
            "get_Count",
            0,
            std::slice::from_ref(&handlers)
        )?,
        Some(Value::I32(0))
    );
    call(&mut vm, list, "Invoke", 1, &[handlers, Value::I32(9)])?;
    assert_eq!(
        vm.invoke_static(probe, "Probe", "Read", &[])?,
        Some(Value::I32(235))
    );
    fs::remove_dir_all(dir)?;
    Ok(())
}
