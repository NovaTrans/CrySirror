// SPDX-License-Identifier: MPL-2.0
use std::{fs, path::PathBuf};
use unity_clr::{Runtime, Value};

#[test]
#[ignore = "set UNITY_DATA to a Unity player's data directory; requires mcs"]
fn nongeneric_stack_and_queue_follow_framework_order() -> Result<(), Box<dyn std::error::Error>> {
    let data = PathBuf::from(std::env::var_os("UNITY_DATA").ok_or("UNITY_DATA")?).join("Managed");
    let dir = std::env::temp_dir().join(format!("crysirror-stack-probe-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    fs::write(
        dir.join("Probe.cs"),
        r#"
using System;
using System.Collections;
public static class Probe {
    public static string Run() {
        var s = new Stack();
        s.Push(1); s.Push("two"); s.Push(3);
        string r = s.Count + ":" + s.Peek();
        foreach (object o in s) r += "," + o;
        r += "|" + s.Pop() + s.Pop() + s.Count;
        try { s.Pop(); s.Pop(); } catch (InvalidOperationException) { r += "|empty"; }
        var q = new Queue(new object[] { "a", "b" });
        q.Enqueue("c");
        r += "|" + q.Dequeue() + q.Peek() + q.Count + q.Contains("c");
        object[] arr = q.ToArray();
        r += "|" + arr.Length + arr[0];
        var e = q.GetEnumerator();
        e.MoveNext(); q.Enqueue("d");
        try { e.MoveNext(); } catch (InvalidOperationException) { r += "|modified"; }
        var c = (Stack)new Stack(new int[] { 7, 8 }).Clone();
        r += "|" + c.Pop();
        return r;
    }
}"#,
    )?;
    let mscorlib = data.join("mscorlib.dll");
    assert!(
        std::process::Command::new("mcs")
            .args(["-target:library", "-nostdlib", &format!("-r:{}", mscorlib.display()), "-out:Probe.dll", "Probe.cs"])
            .current_dir(&dir)
            .status()?
            .success()
    );
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&fs::read(&mscorlib)?)?;
    let probe = vm.load_assembly(&fs::read(dir.join("Probe.dll"))?)?;
    let run = vm.find_method(probe, "Probe", "Run", 0)?;
    let result = vm.invoke(run, &[])?.ok_or("no result")?;
    let text = vm.string_value(&result)?;
    let text = String::from_utf16(&text)?;
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(text, "3:3,3,two,1|3two1|empty|ab2True|2b|modified|8");
    let _ = Value::Null;
    Ok(())
}
