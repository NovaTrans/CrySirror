// SPDX-License-Identifier: MPL-2.0
use super::*;

#[test]
#[ignore = "requires installed UnityEngine assemblies and isolated QA state"]
fn installed_ime_delivers_preedit_commit_and_cancel() -> Result<()> {
    use crysirror_core::service::{HostServices, InputFrame, buttons};
    use glam::Vec2;
    let (mut live, _) = boot("ime")?;
    let session = live.session.as_mut().context("Mono session")?;
    let e = &session.engine;
    let mut vm = live.domain.lock()?;
    let root =
        PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("QA state")?).join("ime-host");
    std::fs::create_dir_all(&root)?;
    let project = serde_json::from_value(serde_json::json!({
        "schema":2,"name":"input test","content_revision":"1","canvas":[640,480],"assets":"assets",
        "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"test"}]
    }))?;
    let mut rt = crysirror_runtime::Runtime::with_asset_root(
        project,
        &root,
        &root.join("state"),
        Default::default(),
    )?;
    let client = ClientId(1);
    let input = e.managed_type(&vm, "UnityEngine.Input")?;
    let gui = e.managed_type(&vm, "UnityEngine.GUIUtility")?;
    const INPUT: &str = "UnityEngine.Input";
    let get = |vm: &mut Runtime, method| -> Result<String> {
        let value = vm
            .invoke_static(input.assembly, INPUT, method, &[])?
            .context("keyboard string")?;
        Ok(crate::native::text(vm, &value)?)
    };
    let mode = |vm: &mut Runtime, n| -> Result<()> {
        vm.invoke_static(
            input.assembly,
            INPUT,
            "set_imeCompositionMode",
            &[Value::I32(n)],
        )?;
        ensure!(
            vm.invoke_static(input.assembly, INPUT, "get_imeCompositionMode", &[])?
                == Some(Value::I32(n))
        );
        Ok(())
    };
    ensure!(get(&mut vm, "get_inputString")?.is_empty());
    // Headless hosts without a keyboard are valid and can acquire one later.
    session.keyboard.poll(e, &mut rt.host, client)?;
    rt.host.text_input.set_presenter_available(true);
    rt.host.text_input.focus(true);
    mode(&mut vm, 1)?;
    let cursor = e.layouts.new_vec2(&mut vm, Vec2::new(12., 34.))?;
    vm.invoke_static(input.assembly, INPUT, "set_compositionCursorPos", &[cursor])?;
    let p = vm
        .invoke_static(input.assembly, INPUT, "get_compositionCursorPos", &[])?
        .context("cursor")?;
    ensure!(e.layouts.vec2(&mut vm, &p)? == Vec2::new(12., 34.));
    session.keyboard.poll(e, &mut rt.host, client)?;
    let lease = rt
        .host
        .text_input
        .presentation()
        .context("active keyboard presenter")?;
    ensure!(lease.spec.ime_allowed && lease.spec.cursor_area == Some([12, 34, 1, 1]));
    rt.host.text_input.preedit("にほん", Some((0, 9)))?;
    session.keyboard.poll(e, &mut rt.host, client)?;
    ensure!(get(&mut vm, "get_compositionString")? == "にほん");
    if let Ok(f) = vm.find_method(
        gui.assembly,
        "UnityEngine.GUIUtility",
        "get_compositionString",
        0,
    ) {
        let raw = vm.invoke(f, &[])?.context("GUIUtility composition")?;
        ensure!(crate::native::text(&vm, &raw)? == "にほん");
    }
    ensure!(get(&mut vm, "get_inputString")?.is_empty());
    ensure!(rt.host.text_input.commit("日本a")?);
    session.keyboard.poll(e, &mut rt.host, client)?;
    ensure!(get(&mut vm, "get_compositionString")?.is_empty());
    ensure!(get(&mut vm, "get_inputString")? == "a");
    ensure!(
        e.input()?.text == "日本a",
        "IMGUI receives the full Unicode commit"
    );
    ensure!(
        rt.host
            .text_input_session_info(client, lease.handle)?
            .committed
            .is_empty()
    );
    e.input()?.text.clear();
    session.keyboard.poll(e, &mut rt.host, client)?;
    ensure!(
        get(&mut vm, "get_inputString")?.is_empty(),
        "commit delivered twice"
    );
    for (key, expected) in [(buttons::ENTER, "\n"), (buttons::BACKSPACE, "\u{8}")] {
        e.input()?.receive(
            InputFrame {
                buttons_pressed: key,
                ..Default::default()
            },
            480.,
        );
        ensure!(get(&mut vm, "get_inputString")? == expected);
    }
    e.input()?.receive(InputFrame::default(), 480.);
    rt.host.text_input.preedit("仮", None)?;
    rt.host.text_input.focus(false);
    session.keyboard.poll(e, &mut rt.host, client)?;
    ensure!(get(&mut vm, "get_compositionString")?.is_empty());
    rt.host.text_input.focus(true);
    rt.host.text_input.preedit("仮", None)?;
    rt.host.text_input.preedit("", None)?;
    session.keyboard.poll(e, &mut rt.host, client)?;
    ensure!(get(&mut vm, "get_inputString")?.is_empty());
    ensure!(get(&mut vm, "get_compositionString")?.is_empty());
    rt.host.text_input.set_presenter_available(false);
    let moved = e.layouts.new_vec2(&mut vm, Vec2::new(20., 40.))?;
    vm.invoke_static(input.assembly, INPUT, "set_compositionCursorPos", &[moved])?;
    session.keyboard.poll(e, &mut rt.host, client)?;
    rt.host.text_input.invalidate();
    rt.host.text_input.set_presenter_available(true);
    rt.host.text_input.focus(true);
    session.keyboard.poll(e, &mut rt.host, client)?;
    session.keyboard.poll(e, &mut rt.host, client)?;
    ensure!(
        rt.host
            .text_input
            .presentation()
            .context("reacquired presenter")?
            .spec
            .cursor_area
            == Some([20, 40, 1, 1])
    );
    mode(&mut vm, 2)?;
    // Reading inputString requests the keyboard even with composition off.
    let _ = get(&mut vm, "get_inputString")?;
    session.keyboard.poll(e, &mut rt.host, client)?;
    ensure!(
        !rt.host
            .text_input
            .presentation()
            .context("retained keyboard")?
            .spec
            .ime_allowed
    );
    mode(&mut vm, 0)?;
    session.keyboard.poll(e, &mut rt.host, client)?;
    ensure!(
        rt.host.text_input.presentation().is_none(),
        "unused text lease retained"
    );
    Ok(())
}
