// SPDX-License-Identifier: MPL-2.0
//! Native getters called by UnityEngine.CoreModule in standalone Mono players.
//! The player owns the clock and publishes one snapshot for each callback phase.
use anyhow::{Context, Result, ensure};
use crysirror_dotnet::clr::{Error, Runtime, Value, runtime::MethodKey};
use std::sync::{Arc, Mutex};

pub struct PlayerIdentity {
    pub company_name: String,
    pub product_name: String,
    pub unity_version: String,
}

impl PlayerIdentity {
    /// Standalone app.info stores company and product on separate UTF-8 lines.
    /// The engine version comes from the serialized file header. The application's
    /// bundle version is a separate PlayerSettings field.
    pub fn from_app_info(unity_version: &str, bytes: &[u8]) -> Result<Self> {
        let text = std::str::from_utf8(bytes)?.trim_start_matches('\u{feff}');
        let mut lines = text.lines();
        let company_name = lines.next().context("app.info company line")?.to_owned();
        let product_name = lines.next().context("app.info product line")?.to_owned();
        ensure!(lines.next().is_none(), "unexpected app.info contents");
        Ok(Self {
            company_name,
            product_name,
            unity_version: unity_version.to_owned(),
        })
    }
}

/// Time at the start of the current update (or physics step during FixedUpdate).
/// Scaled elapsed time can pause without freezing the frame number or unscaled
/// time. Scene elapsed time belongs to the host's current level.
#[derive(Clone, Copy, Debug)]
pub struct FrameTime {
    pub frame_count: i32,
    pub time: f64,
    pub delta_time: f32,
    pub unscaled_time: f64,
    pub unscaled_delta_time: f32,
    pub time_since_level_load: f64,
    pub in_fixed_time_step: bool,
}

#[derive(Clone, Default)]
pub struct PlayerClock(Arc<Mutex<Option<FrameTime>>>);

impl PlayerClock {
    pub fn publish(&self, time: FrameTime) -> crysirror_dotnet::clr::Result<()> {
        *self
            .0
            .lock()
            .map_err(|_| Error::Host("Unity clock lock poisoned".into()))? = Some(time);
        Ok(())
    }

    fn sample(&self) -> crysirror_dotnet::clr::Result<FrameTime> {
        self.0
            .lock()
            .map_err(|_| Error::Host("Unity clock lock poisoned".into()))?
            .ok_or_else(|| Error::Host("Unity player has not published frame timing".into()))
    }
}

/// The serialized file header contains UnityEditor.BuildTarget, while guest
/// code compares UnityEngine.RuntimePlatform. Width-specific standalone builds
/// report the same platform. Unknown build targets may still be inspected.
pub(crate) fn install_platform(vm: &mut Runtime, build_target: i32) {
    vm.bind(
        MethodKey::new("UnityEngine.Application", "get_platform", &[], true),
        move |_, _| {
            let runtime_platform = match build_target {
                2 | 3 | 4 | 27 => 1, // OSXPlayer
                5 | 19 => 2,         // WindowsPlayer
                17 | 24 | 25 => 13,  // LinuxPlayer
                _ => {
                    return Err(Error::Unsupported(format!(
                        "Unity RuntimePlatform for BuildTarget {build_target}"
                    )));
                }
            };
            Ok(Some(Value::I32(runtime_platform)))
        },
    );
}

/// Registers the no-argument internal calls present in the 2017.4, 2018.2,
/// and 2019.4 player CoreModule assemblies. In 2017.4 isEditor is an
/// internal call. Later players supply its managed method body.
pub fn install(vm: &mut Runtime, identity: PlayerIdentity) -> PlayerClock {
    for (getter, text) in [
        ("get_companyName", identity.company_name),
        ("get_productName", identity.product_name),
        ("get_unityVersion", identity.unity_version),
    ] {
        vm.bind(
            MethodKey::new("UnityEngine.Application", getter, &[], true),
            move |vm, _| Ok(Some(Value::Object(vm.string(&text)?))),
        );
    }
    vm.bind(
        MethodKey::new("UnityEngine.Application", "get_isPlaying", &[], true),
        |_, _| Ok(Some(Value::I32(1))),
    );

    vm.bind(
        MethodKey::new("UnityEngine.Application", "get_isEditor", &[], true),
        |_, _| Ok(Some(Value::I32(0))),
    );

    let clock = PlayerClock::default();
    let getters: &[(&str, fn(FrameTime) -> Value)] = &[
        ("get_frameCount", |t| Value::I32(t.frame_count)),
        ("get_time", |t| Value::F32(t.time as f32)),
        ("get_deltaTime", |t| Value::F32(t.delta_time)),
        ("get_unscaledTime", |t| Value::F32(t.unscaled_time as f32)),
        ("get_unscaledDeltaTime", |t| {
            Value::F32(t.unscaled_delta_time)
        }),
        ("get_timeSinceLevelLoad", |t| {
            Value::F32(t.time_since_level_load as f32)
        }),
        ("get_inFixedTimeStep", |t| {
            Value::I32(i32::from(t.in_fixed_time_step))
        }),
    ];
    for &(getter, read) in getters {
        let clock = clock.clone();
        vm.bind(
            MethodKey::new("UnityEngine.Time", getter, &[], true),
            move |_, _| Ok(Some(read(clock.sample()?))),
        );
    }
    clock
}

/// The logical game render target, shared by window presentation and headless capture.
pub fn install_screen(vm: &mut Runtime, canvas: [u32; 2]) -> Result<()> {
    for (getter, extent) in [("get_width", canvas[0]), ("get_height", canvas[1])] {
        let extent = i32::try_from(extent)?;
        ensure!(extent > 0, "invalid Unity render target extent");
        vm.bind(
            MethodKey::new("UnityEngine.Screen", getter, &[], true),
            move |_, _| Ok(Some(Value::I32(extent))),
        );
    }
    Ok(())
}

#[cfg(feature = "player")]
pub(crate) fn string_array(
    vm: &mut Runtime,
    items: impl ExactSizeIterator<Item = String>,
) -> Result<Value, Error> {
    use crysirror_dotnet::clr::{TypeHandle, value::ObjectData};
    vm.heap.check_array_allocation_for_type(
        &TypeHandle::builtin(14),
        items.len(),
        1,
        &Value::Null,
    )?;
    let mut roots = Vec::with_capacity(items.len());
    for name in items {
        let obj = vm.string(&name)?;
        roots.push(vm.root(obj)?);
    }
    let elements = roots
        .iter()
        .map(|r| Value::Object(r.object()))
        .collect::<Vec<_>>();
    Ok(Value::Object(vm.heap.allocate(ObjectData::Array {
        element_type: TypeHandle::builtin(14),
        lengths: vec![elements.len()],
        lower_bounds: vec![0],
        elements: elements.into(),
    })?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_identity_preserves_names_and_engine_version() {
        let player =
            PlayerIdentity::from_app_info("2019.4.9f1", b"\xef\xbb\xbfA Studio\r\nGame 2\r\n")
                .unwrap();
        assert_eq!(player.company_name, "A Studio");
        assert_eq!(player.product_name, "Game 2");
        assert_eq!(player.unity_version, "2019.4.9f1");
        assert!(PlayerIdentity::from_app_info("2019.4.9f1", b"studio only").is_err());
    }

    #[test]
    #[ignore = "set UNITY_DATA to the original Koikatsu Sunshine data directory"]
    fn installed_addressables_select_the_windows_player_target() -> Result<()> {
        use crysirror_core::service::MemoryAssetReader;
        use std::{fs, path::PathBuf};
        let data = PathBuf::from(std::env::var_os("UNITY_DATA").context("UNITY_DATA")?);
        let managers = crate::SerializedFile::open(Arc::new(MemoryAssetReader(
            fs::read(data.join("globalgamemanagers"))?.into(),
        )))?;
        ensure!(
            matches!(managers.platform, 5 | 19),
            "expected original Windows build target, found {}",
            managers.platform
        );
        let mut vm = Runtime::new();
        let managed = data.join("Managed");
        for f in [
            "mscorlib.dll",
            "System.dll",
            "System.Core.dll",
            "netstandard.dll",
        ] {
            vm.load_assembly(&fs::read(managed.join(f))?)?;
        }
        let core = vm.load_assembly(&fs::read(managed.join("UnityEngine.CoreModule.dll"))?)?;
        let addressables = vm.load_assembly(&fs::read(managed.join("Unity.Addressables.dll"))?)?;
        install_platform(&mut vm, managers.platform);
        for (name, value) in [
            ("get_platform", 2),
            ("get_isMobilePlatform", 0),
            ("get_isConsolePlatform", 0),
        ] {
            assert_eq!(
                vm.invoke_static(core, "UnityEngine.Application", name, &[])?,
                Some(Value::I32(value))
            );
        }
        assert_eq!(
            vm.invoke_static(
                addressables,
                "UnityEngine.AddressableAssets.PlatformMappingService",
                "GetPlatform",
                &[]
            )?,
            Some(Value::I32(1))
        );
        assert!(data.join("StreamingAssets/aa/Windows").is_dir());
        for (build_target, platform) in [(5, 2), (2, 1), (24, 13)] {
            install_platform(&mut vm, build_target);
            assert_eq!(
                vm.invoke_static(core, "UnityEngine.Application", "get_platform", &[])?,
                Some(Value::I32(platform))
            );
        }
        install_platform(&mut vm, -2);
        assert!(
            vm.invoke_static(core, "UnityEngine.Application", "get_platform", &[])
                .is_err()
        );
        Ok(())
    }

    #[test]
    #[ignore = "set UNITY_DATA to an installed Mono player data directory"]
    fn installed_coremodule_application_and_time() {
        use std::{fs, path::PathBuf};
        let dir = PathBuf::from(std::env::var_os("UNITY_DATA").expect("UNITY_DATA"));
        let mut vm = Runtime::new();
        let id = vm
            .load_assembly(&fs::read(dir.join("Managed/UnityEngine.CoreModule.dll")).unwrap())
            .unwrap();
        let info = fs::read(dir.join("app.info")).unwrap();
        let identity = PlayerIdentity::from_app_info("test-engine-version", &info).unwrap();
        let product_name = identity.product_name.clone();
        let company_name = identity.company_name.clone();
        let clock = install(&mut vm, identity);
        for (getter, expected) in [
            ("get_companyName", &*company_name),
            ("get_productName", &*product_name),
            ("get_unityVersion", "test-engine-version"),
        ] {
            let Some(Value::Object(s)) = vm
                .invoke_static(id, "UnityEngine.Application", getter, &[])
                .unwrap()
            else {
                panic!("expected a managed string")
            };
            assert_eq!(vm.get_string(s).unwrap(), expected);
        }
        assert_eq!(
            vm.invoke_static(id, "UnityEngine.Application", "get_isPlaying", &[])
                .unwrap(),
            Some(Value::I32(1))
        );
        assert!(
            vm.invoke_static(id, "UnityEngine.Time", "get_time", &[])
                .is_err()
        );
        assert_eq!(
            vm.invoke_static(id, "UnityEngine.Application", "get_isEditor", &[])
                .unwrap(),
            Some(Value::I32(0))
        );
        let fixed = FrameTime {
            frame_count: 7,
            time: 1.25,
            unscaled_time: 2.5,
            delta_time: 0.125,
            unscaled_delta_time: 0.25,
            time_since_level_load: 0.5,
            in_fixed_time_step: true,
        };
        clock.publish(fixed).unwrap();
        for (getter, expected) in [
            ("get_frameCount", Value::I32(7)),
            ("get_time", Value::F32(1.25)),
            ("get_unscaledTime", Value::F32(2.5)),
            ("get_deltaTime", Value::F32(0.125)),
            ("get_unscaledDeltaTime", Value::F32(0.25)),
            ("get_timeSinceLevelLoad", Value::F32(0.5)),
            ("get_inFixedTimeStep", Value::I32(1)),
        ] {
            assert_eq!(
                vm.invoke_static(id, "UnityEngine.Time", getter, &[])
                    .unwrap(),
                Some(expected)
            );
        }
        clock
            .publish(FrameTime {
                frame_count: 8,
                delta_time: 0.0,
                unscaled_time: 2.75,
                in_fixed_time_step: false,
                ..fixed
            })
            .unwrap();
        for (getter, expected) in [
            ("get_frameCount", Value::I32(8)),
            ("get_time", Value::F32(1.25)),
            ("get_deltaTime", Value::F32(0.0)),
            ("get_unscaledTime", Value::F32(2.75)),
            ("get_inFixedTimeStep", Value::I32(0)),
        ] {
            assert_eq!(
                vm.invoke_static(id, "UnityEngine.Time", getter, &[])
                    .unwrap(),
                Some(expected)
            );
        }
    }
}
