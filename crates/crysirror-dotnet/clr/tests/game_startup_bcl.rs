// SPDX-License-Identifier: MPL-2.0
use std::{error::Error, fs, path::PathBuf, process::Command};
use unity_clr::{Runtime, Value};

#[test]
#[ignore = "requires UNITY_GAMES installed player roots and mcs"]
fn original_mono_search_activation_and_xml_settings() -> Result<(), Box<dyn Error>> {
    let root = PathBuf::from(std::env::var("UNITY_GAMES")?);
    let temp = std::env::temp_dir().join(format!(
        "crysirror-bcl-startup-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    fs::create_dir(&temp)?;
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(temp.clone());
    fs::write(
        temp.join("Probe.cs"),
        r#"
using System;
using System.Xml;
public class Created {public int State; public Created() {State=43;}}
public class Hidden {private Hidden() {}}
public static class Probe {
 public static int Search(string needle) {
  string[] items={"first",null,"last","first"};
  return Array.IndexOf(items,needle);
 }
 public static int Range(){return Array.IndexOf(new[]{4,9,4},4,1,2);}
 public static Type PublicType(){return typeof(Created);}
 public static int Read(object value){return ((Created)value).State;}
 public static bool PrivateCtor(){return Activator.CreateInstance(typeof(Hidden), true) is Hidden;}
 public static object RejectPrivate(){return Activator.CreateInstance(typeof(Hidden), false);}
 public static int White(XmlReaderSettings s){return s.IgnoreWhitespace?1:0;}
 public static int Dtd(XmlReaderSettings s){return (int)s.DtdProcessing;}
 public static long Limit(XmlReaderSettings s){return s.MaxCharactersFromEntities;}
 public static void External(XmlReaderSettings s, XmlResolver resolver){s.XmlResolver=resolver;}
 public static object Open(string uri){return XmlReader.Create(uri);}
}"#,
    )?;
    assert!(
        Command::new("mcs")
            .args([
                "-target:library",
                "-r:System.Xml",
                "-out:Probe.dll",
                "Probe.cs"
            ])
            .current_dir(&temp)
            .status()?
            .success()
    );
    let probe = fs::read(temp.join("Probe.dll"))?;
    let call = |vm: &mut Runtime,
                id: usize,
                ty: &str,
                name: &str,
                n: usize,
                args: &[Value]|
     -> unity_clr::Result<Option<Value>> {
        let m = vm.find_method(id, ty, name, n)?;
        vm.invoke(m, args)
    };
    for data in [
        "game-illusion-AI-Syoujyo/AI-Syoujyo_Data",
        "game-illusion-AI-Syoujyo/StudioNEOV2_Data",
        "game-illusion-Koikatsu-Sunshine/KoikatsuSunshine_Data",
        "game-illusion-Emotion-Creators/EmotionCreators_Data",
    ] {
        let dir = root.join(data).join("Managed");
        let mut vm = Runtime::with_game_config(Default::default());
        vm.load_assembly(&fs::read(dir.join("mscorlib.dll"))?)?;
        let probe = vm.load_assembly(&probe)?;
        if data.contains("AI-Syoujyo") {
            let mk = |vm: &mut Runtime, v: &str| -> unity_clr::Result<Value> {
                Ok(Value::Object(vm.string(v)?))
            };
            let first = mk(&mut vm, "first")?;
            let missing = mk(&mut vm, "FIRST")?;
            let last = mk(&mut vm, "last")?;
            for (v, idx) in [(first, 0), (Value::Null, 1), (last, 2), (missing, -1)] {
                assert_eq!(
                    call(&mut vm, probe, "Probe", "Search", 1, &[v])?,
                    Some(Value::I32(idx))
                );
            }
            assert_eq!(
                call(&mut vm, probe, "Probe", "Range", 0, &[])?,
                Some(Value::I32(2))
            );
        } else if data.contains("Sunshine") {
            vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
            let rm = vm.load_assembly(&fs::read(dir.join("Unity.ResourceManager.dll"))?)?;
            let name = "UnityEngine.ResourceManagement.Util.DefaultAllocationStrategy";
            let strat = vm.find_type(rm, name)?;
            let strat = Value::Object(vm.new_object(&strat)?);
            let ty = call(&mut vm, probe, "Probe", "PublicType", 0, &[])?.ok_or("type")?;
            let created = call(&mut vm, rm, name, "New", 2, &[strat, ty, Value::I32(7)])?
                .ok_or("created instance")?;
            assert_eq!(
                call(&mut vm, probe, "Probe", "Read", 1, &[created])?,
                Some(Value::I32(43))
            );
            assert_eq!(
                call(&mut vm, probe, "Probe", "PrivateCtor", 0, &[])?,
                Some(Value::I32(1))
            );
            assert!(
                call(&mut vm, probe, "Probe", "RejectPrivate", 0, &[])
                    .unwrap_err()
                    .to_string()
                    .contains("MissingMethodException")
            );
        } else {
            let xml = vm.load_assembly(&fs::read(dir.join("System.Xml.dll"))?)?;
            let xl = vm.load_assembly(&fs::read(dir.join("System.Xml.Linq.dll"))?)?;
            for (flags, white) in [(0, 1), (1, 0)] {
                let s = call(
                    &mut vm,
                    xl,
                    "System.Xml.Linq.XNode",
                    "GetXmlReaderSettings",
                    1,
                    &[Value::I32(flags)],
                )?
                .ok_or("settings")?;
                for (name, expected) in [
                    ("White", Value::I32(white)),
                    ("Dtd", Value::I32(2)),
                    ("Limit", Value::I64(10_000_000)),
                ] {
                    assert_eq!(
                        call(&mut vm, probe, "Probe", name, 1, std::slice::from_ref(&s))?,
                        Some(expected)
                    );
                }
                let ty = vm.find_type(xml, "System.Xml.XmlUrlResolver")?;
                let resolver = Value::Object(vm.new_object(&ty)?);
                assert!(
                    call(&mut vm, probe, "Probe", "External", 2, &[s, resolver])
                        .unwrap_err()
                        .to_string()
                        .contains("external resolvers")
                );
            }
            let uri = Value::Object(vm.string("file:///not-a-game-root/config.xml")?);
            assert!(call(&mut vm, probe, "Probe", "Open", 1, &[uri]).is_err());
        }
    }
    Ok(())
}

#[test]
fn native_hash_set_uses_domain_comparer_and_string_contents() -> unity_clr::Result<()> {
    let mut rt = Runtime::with_game_config(Default::default());
    let string_type = unity_clr::TypeHandle::builtin(14);
    let (set, comparer) = rt.new_default_hash_set(string_type.clone())?;
    let (other_set, other_comparer) = rt.new_default_hash_set(string_type)?;
    assert_eq!(comparer.object(), other_comparer.object());

    let first = rt.string("Example.Type")?;
    assert!(rt.hash_set_insert(&set, Value::Object(first))?);
    rt.collect_garbage()?;
    let equal = rt.string("Example.Type")?;
    assert_ne!(first, equal);
    assert!(!rt.hash_set_insert(&set, Value::Object(equal))?);
    assert!(rt.hash_set_insert(&other_set, Value::Object(equal))?);
    let lower = rt.string("example.type")?;
    assert!(rt.hash_set_insert(&set, Value::Object(lower))?);
    assert!(rt.hash_set_insert(&set, Value::Null)?);
    assert!(!rt.hash_set_insert(&set, Value::Null)?);
    assert!(rt.hash_set_insert(&set, Value::I32(7)).is_err());
    Ok(())
}
