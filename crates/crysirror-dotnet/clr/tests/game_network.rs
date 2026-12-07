// SPDX-License-Identifier: MPL-2.0
use std::{fs, path::PathBuf};
use unity_clr::{Runtime, runtime::MethodKey};
#[test]
#[ignore = "set UNITY_DATA to an installed AI, StudioNEOV2, or EmotionCreators data directory"]
fn original_get_mac_selects_from_only_the_granted_network_view()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let data = PathBuf::from(std::env::var_os("UNITY_DATA").ok_or("UNITY_DATA")?).join("Managed");
    let ty = "YS_Assist";
    let load = || -> std::result::Result<(Runtime, usize), Box<dyn std::error::Error>> {
        let mut vm = Runtime::with_game_config(Default::default());
        for f in [
            "mscorlib.dll",
            "UnityEngine.dll",
            "UnityEngine.CoreModule.dll",
        ] {
            vm.load_assembly(&fs::read(data.join(f))?)?;
        }
        // EmotionCreators logs its selected address. Capture the original log
        // of this synthetic interface inside this test domain.
        let captured = std::sync::Mutex::new(Vec::<String>::new());
        vm.bind(
            MethodKey::new("UnityEngine.Debug", "Log", &["System.Object"], true),
            move |vm, args| {
                let text = vm.get_string(args[0].as_object()?)?;
                captured.lock().unwrap().push(text);
                Ok(None)
            },
        );
        for file in ["IL.dll", "Assembly-CSharp.dll"] {
            let path = data.join(file);
            if path.is_file() {
                let id = vm.load_assembly(&fs::read(path)?)?;
                if vm.find_method(id, ty, "GetMacAddress", 0).is_ok() {
                    return Ok((vm, id));
                }
            }
        }
        Err("original YS_Assist::GetMacAddress missing".into())
    };
    let (mut vm, a) = load()?;
    let error = vm
        .invoke_static(a, ty, "GetMacAddress", &[])
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("NetworkInterface::GetAllNetworkInterfaces"),
        "{error}"
    );
    vm.set_game_network_interfaces(vec![])?;
    for method in ["GetMacAddress", "CreateIrregularStringFromMacAddress"] {
        let out = vm.invoke_static(a, ty, method, &[])?.unwrap().as_object()?;
        assert_eq!(vm.get_string(out)?, "");
    }
    let (mut vm, a) = load()?;
    // Synthetic interface addresses, including one with the wrong byte length.
    vm.set_game_network_interfaces(vec![
        vec![],
        vec![0; 8],
        vec![2, 0, 0, 0, 0, 0xaf],
        vec![2, 0, 0, 0, 0, 1],
    ])?;
    assert!(vm.set_game_network_interfaces(vec![]).is_err());
    let out = vm
        .invoke_static(a, ty, "GetMacAddress", &[])?
        .unwrap()
        .as_object()?;
    assert_eq!(vm.get_string(out)?, "0200000000AF");
    Ok(())
}

#[test]
#[ignore = "requires the Mono C# compiler to build the synthetic caller"]
fn managed_physical_address_bytes_are_independent_copies() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = std::env::temp_dir().join(format!(
        "crysirror-link-bytes-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    fs::create_dir(&dir)?;
    fs::write(
        dir.join("Probe.cs"),
        r#"
using System.Net.NetworkInformation;
public static class Probe {
    public static bool Copies() {
        var physical = NetworkInterface.GetAllNetworkInterfaces()[0].GetPhysicalAddress();
        var first = physical.GetAddressBytes();
        first[0] = 0xff;
        var second = physical.GetAddressBytes();
        return first != second && second[0] == 2 && second[1] == 9 && second[2] == 0xaf;
    }
}"#,
    )?;
    let status = std::process::Command::new("mcs")
        .args(["-target:library", "-out:Probe.dll", "Probe.cs"])
        .current_dir(&dir)
        .status()?;
    assert!(status.success());
    let mut vm = Runtime::with_game_config(Default::default());
    vm.set_game_network_interfaces(vec![vec![2, 9, 0xaf]])?;
    let a = vm.load_assembly(&fs::read(dir.join("Probe.dll"))?)?;
    assert_eq!(
        vm.invoke_static(a, "Probe", "Copies", &[])?,
        Some(unity_clr::Value::I32(1))
    );
    fs::remove_dir_all(dir)?;
    Ok(())
}
