// SPDX-License-Identifier: MPL-2.0
use super::*;
use anyhow::{Context, Result};
use crysirror_core::state::ClientId;
use crysirror_runtime::vfs::DiskVfs;
use std::{fs, path::PathBuf, process::Command};

#[test]
#[ignore = "set UNITY_DATA to EmotionCreators_Data; requires mcs"]
fn original_setup_xml_in_scoped_storage() -> Result<()> {
    let data = PathBuf::from(std::env::var_os("UNITY_DATA").context("UNITY_DATA")?);
    let temp = std::env::temp_dir().join(format!(
        "crysirror-xml-{}-{}",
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
using System.Xml;
public static class Probe {
 public static string Language(string path, XmlReaderSettings settings) {
  XmlReader r=XmlReader.Create(path,settings);
  try {while(r.Read()) if(r.NodeType==XmlNodeType.Element && r.Name=="Language" && r.Read())
   return r.Value;
   return null;} finally {r.Close();}
 }
}"#,
    )?;
    anyhow::ensure!(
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
    let install = data.parent().context("player installation")?;
    let mut vfs = DiskVfs::new(install, &temp.join("qa"))?;
    vfs.register(ClientId(1), "unity", "xml")?;
    let store = vfs.storage(ClientId(1))?;
    let mut vm = Runtime::with_game_config(Default::default());
    let managed = data.join("Managed");
    vm.load_assembly(&fs::read(managed.join("mscorlib.dll"))?)?;
    vm.load_assembly(&fs::read(managed.join("System.Xml.dll"))?)?;
    let xl = vm.load_assembly(&fs::read(managed.join("System.Xml.Linq.dll"))?)?;
    let probe = vm.load_assembly(&fs::read(temp.join("Probe.dll"))?)?;
    crate::player_paths::install(&mut vm, "EmotionCreators_Data", store.clone());
    let settings = vm.find_method(xl, "System.Xml.Linq.XNode", "GetXmlReaderSettings", 1)?;
    let settings = vm
        .invoke(settings, &[Value::I32(0)])?
        .context("shipped settings")?;
    let read = vm.find_method(probe, "Probe", "Language", 2)?;
    let run = |vm: &mut Runtime, path: &str| -> anyhow::Result<String> {
        let uri = Value::Object(vm.string(path)?);
        let value = vm
            .invoke(read.clone(), &[uri, settings.clone()])?
            .context("returned void")?;
        Ok(vm.get_string(value.as_object()?)?)
    };
    let path = "C:/game/UserData/setup.xml";
    assert!(run(&mut vm, path).is_err());
    let src = VfsPath::new(Mount::Asset, "UserData/setup.xml")?;
    let native = store.read(&src)?;
    anyhow::ensure!(
        native.starts_with(&[0xff, 0xfe]),
        "expected original UTF-16LE configuration"
    );
    let decoded = String::from_utf16(
        &native[2..]
            .chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect::<Vec<_>>(),
    )?;
    let expected = decoded
        .split_once("<Language>")
        .and_then(|(_, s)| s.split_once("</Language>"))
        .context("retail Language element")?
        .0;
    let dest = VfsPath::new(Mount::Save, "installed/UserData/setup.xml")?;
    store.create_directory(&VfsPath::new(Mount::Save, "installed")?)?;
    store.create_directory(&VfsPath::new(Mount::Save, "installed/UserData")?)?;
    store.write_atomic_existing_parent(&dest, &native)?;
    assert_eq!(run(&mut vm, path)?, expected);
    for foreign in [
        "https://example.invalid/x",
        "file:///etc/hosts",
        "C:/outside/x",
        "//server/share/x",
    ] {
        assert!(run(&mut vm, foreign).is_err(), "{foreign}");
    }
    store.write_atomic_existing_parent(&dest,br#"<!DOCTYPE Setting [<!ENTITY blocked SYSTEM "file:///ungranted">]><Setting><Language>&blocked;</Language></Setting>"#)?;
    let error = run(&mut vm, path).unwrap_err();
    assert!(
        format!("{error:#}").contains("DTD parsing is not implemented"),
        "{error:#}"
    );
    Ok(())
}
