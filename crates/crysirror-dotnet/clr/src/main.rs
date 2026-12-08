use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Component, Path, PathBuf};
use unity_clr::compatibility::Severity;
use unity_clr::deployment::{read_bounded, DeploymentOptions, DeploymentPlan};
use unity_clr::metadata::native_image::{inspect_native_image, NativeImagePolicy};
use unity_clr::metadata::portable_pdb::{PdbLimits, PortablePdb};
use unity_clr::{
    Assembly, BigIntegerFloatMode, Error, LinqIntegerSumMode, ResourceLimits, Runtime,
    RuntimeConfig, StrongNamePolicy, Value,
};

fn main() {
    let json_errors = match std::env::var("UNITY_CLR_ERROR_FORMAT") {
        Ok(value) if value == "json" => true,
        Ok(value) if value == "text" => false,
        Err(std::env::VarError::NotPresent) => false,
        _ => {
            eprintln!("host error: UNITY_CLR_ERROR_FORMAT must be text or json");
            std::process::exit(1);
        }
    };
    match run() {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            if json_errors {
                eprintln!("{}", error.to_json());
            } else {
                eprintln!("{error}");
            }
            std::process::exit(1)
        }
    }
}

fn environment_resource_limits() -> unity_clr::Result<ResourceLimits> {
    fn limit(name: &str) -> unity_clr::Result<Option<usize>> {
        let text = match std::env::var(name) {
            Ok(text) => text,
            Err(std::env::VarError::NotPresent) => return Ok(None),
            Err(_) => {
                return Err(Error::Host(format!(
                    "{name} must contain an unsigned decimal integer"
                )))
            }
        };
        if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(Error::Host(format!(
                "{name} must contain an unsigned decimal integer"
            )));
        }
        text.parse()
            .map(Some)
            .map_err(|_| Error::Host(format!("{name} exceeds the host's resource counter width")))
    }
    let mut policy = ResourceLimits::default();
    policy.heap.max_live_objects = limit("UNITY_CLR_MAX_OBJECTS")?;
    policy.heap.max_live_payload_bytes = limit("UNITY_CLR_MAX_HEAP_BYTES")?;
    policy.heap.max_object_payload_bytes = limit("UNITY_CLR_MAX_OBJECT_BYTES")?;
    policy.heap.max_array_elements = limit("UNITY_CLR_MAX_ARRAY_ELEMENTS")?;
    policy.heap.max_string_code_units = limit("UNITY_CLR_MAX_STRING_UNITS")?;
    policy.heap.max_pinned_buffer_bytes = limit("UNITY_CLR_MAX_PINNED_BYTES")?;
    policy.max_metadata_bytes = limit("UNITY_CLR_MAX_METADATA_BYTES")?;
    policy.max_metadata_image_bytes = limit("UNITY_CLR_MAX_IMAGE_BYTES")?;
    policy.max_loaded_assemblies = limit("UNITY_CLR_MAX_ASSEMBLIES")?;
    policy.max_live_tasks = limit("UNITY_CLR_MAX_TASKS")?;
    policy.max_guest_threads = limit("UNITY_CLR_MAX_GUEST_THREADS")?;
    policy.max_queued_pool_work = limit("UNITY_CLR_MAX_POOL_QUEUE")?;
    policy.max_decompressed_bytes_per_stream = limit("UNITY_CLR_MAX_DECOMPRESSED_BYTES")?;
    policy.max_compression_state_bytes_per_stream = limit("UNITY_CLR_MAX_COMPRESSION_STATE_BYTES")?;
    policy.max_archive_entries = limit("UNITY_CLR_MAX_ARCHIVE_ENTRIES")?;
    Ok(policy)
}

fn run() -> Result<i32, Error> {
    let mut args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        eprintln!("usage:\n  unity-clr symbols FILE [--pdb FILE|--embedded] [--source DOCUMENT_ID FILE] [--json]\n  unity-clr native-image FILE [--json]\n  unity-clr strong-name FILE [--policy skip|verify-if-present|require-verified] [--max-work N] [--json]\n  unity-clr deployment FILE [--deps-file FILE] [--runtimeconfig FILE] [--runtime-root DIR] [--probing-path DIR] [--rid RID] [--json]\n  unity-clr platform [--json]\n  unity-clr legacy-policy [FILE] [--json]\n  unity-clr inspect FILE\n  unity-clr compat FILE [--json] [--check] [--reference FILE ...] [--no-probe]\n  unity-clr invoke FILE [--reference FILE ...] [--no-probe] TYPE METHOD [i32 ...]\n  unity-clr run FILE [--reference FILE ...] [--no-probe] [--] [arguments ...]\nHost options --deployment, --deps-file, --runtimeconfig, --runtime-root, --probing-path and --rid enable explicit manifest loading. --native-images reject|il-fallback controls native-image admission. --pdb FILE or --embedded-pdb attaches verified symbols. --diagnostics emits schema 2 inner/IL/source diagnostics; --native-backtrace adds the actual host-return backtrace. Host option --bigint-float legacy|nearest-even selects BigInteger floating conversion independently of TFM. Host option --linq-integer-sum-mode scalar|coreclr8-vector128|coreclr8-vector256 selects integer Sum order (default coreclr8-vector256). Host options --strong-name-policy skip|verify-if-present|require-verified and --strong-name-max-work N control actual RSA/SHA1 verification at admission; default skip reports not_verified. Host options precede method/guest arguments. compat is read-only preflight, not a compatibility certificate. --check exits 2 for known blockers.\nEnvironment: UNITY_CLR_ERROR_FORMAT=text|json selects stderr diagnostics. UNITY_CLR_GC_STRESS=1, UNITY_CLR_MAX_STEPS=N. Optional nonnegative limits: UNITY_CLR_MAX_OBJECTS, UNITY_CLR_MAX_HEAP_BYTES, UNITY_CLR_MAX_OBJECT_BYTES, UNITY_CLR_MAX_ARRAY_ELEMENTS, UNITY_CLR_MAX_STRING_UNITS, UNITY_CLR_MAX_PINNED_BYTES, UNITY_CLR_MAX_METADATA_BYTES, UNITY_CLR_MAX_IMAGE_BYTES, UNITY_CLR_MAX_ASSEMBLIES, UNITY_CLR_MAX_TASKS, UNITY_CLR_MAX_GUEST_THREADS, UNITY_CLR_MAX_POOL_QUEUE, UNITY_CLR_MAX_DECOMPRESSED_BYTES, UNITY_CLR_MAX_COMPRESSION_STATE_BYTES, UNITY_CLR_MAX_ARCHIVE_ENTRIES. Limits apply to invoke/run/compat; see docs/RESOURCE_BUDGETS.md.");
        return Ok(0);
    }
    let cmd = args.remove(0);
    if cmd == "legacy-policy" {
        let mut json = false;
        let mut path = None;
        for arg in args {
            if arg == "--json" && !json {
                json = true;
            } else if !arg.starts_with('-') && path.is_none() {
                path = Some(arg);
            } else {
                return Err(Error::Host("legacy-policy accepts [FILE] [--json]".into()));
            }
        }
        if let Some(path) = path {
            let assembly = Assembly::parse_for_execution(&read_bounded(Path::new(&path), 128 * 1024 * 1024)?)?;
            let report = unity_clr::legacy_policy::inspect_assembly(&assembly)?;
            if json { println!("{}", report.to_json()); } else { println!("{report}"); }
        } else {
            let report = unity_clr::legacy_policy::LegacyPolicyReport::current();
            if json { println!("{}", report.to_json()); } else { println!("{report}"); }
        }
        return Ok(0);
    }
    if cmd == "platform" {
        let platform = unity_clr::HostPlatform::current();
        if args.is_empty() {
            println!("{platform}");
        } else if args == ["--json"] {
            println!("{}", platform.to_json());
        } else {
            return Err(Error::Host("platform accepts only --json".into()));
        }
        return Ok(0);
    }
    if !matches!(
        cmd.as_str(),
        "inspect" | "compat" | "invoke" | "run" | "symbols" | "native-image" | "deployment" | "strong-name"
    ) {
        return Err(Error::Host(format!("unknown command {cmd}")));
    }
    if args.is_empty() {
        return Err(Error::Host("missing assembly path".into()));
    }
    let path = args.remove(0);
    if cmd == "strong-name" {
        let mut policy = StrongNamePolicy::VerifyIfPresent;
        let mut max_work = unity_clr::metadata::strong_name::DEFAULT_MAX_WORK;
        while !args.is_empty() {
            match args.remove(0).as_str() {
                "--json" => {},
                "--policy" if !args.is_empty() => {
                    policy = args.remove(0).parse::<StrongNamePolicy>()
                        .map_err(|error| Error::Host(error.to_string()))?;
                },
                "--max-work" if !args.is_empty() => {
                    max_work = args.remove(0).parse::<u64>()
                        .map_err(|_| Error::Host("--max-work requires an unsigned integer".into()))?;
                },
                _ => return Err(Error::Host("strong-name accepts FILE [--policy skip|verify-if-present|require-verified] [--max-work N] [--json]".into())),
            }
        }
        let mut assembly = Assembly::parse_for_execution(
            &read_bounded(Path::new(&path), 128 * 1024 * 1024)?
        )?;
        let outcome = assembly.enforce_strong_name_policy(policy, max_work);
        println!("{}", assembly.strong_name_verification.to_json());
        outcome?;
        return Ok(0);
    }
    if cmd == "native-image" {
        if !args.is_empty() && args != ["--json"] {
            return Err(Error::Host("native-image accepts FILE [--json]".into()));
        }
        let info = inspect_native_image(&read_bounded(Path::new(&path), 128 * 1024 * 1024)?)?;
        if args == ["--json"] {
            println!("{{\"kind\":{},\"machine\":{},\"pe_magic\":{},\"cli_flags\":{},\"native_entry_point\":{},\"managed_native_rva\":{},\"managed_native_size\":{},\"il_fallback_allowed\":{},\"native_execution\":false}}",
                unity_clr::deployment::json::quote(&format!("{:?}",info.kind)),info.machine,info.pe_magic,info.cli_flags,info.native_entry_point,info.managed_native_rva,info.managed_native_size,info.enforce(NativeImagePolicy::IlFallback).is_ok());
        } else {
            println!(
                "{info:?}\nNative execution: unavailable; IL fallback accepted: {}",
                info.enforce(NativeImagePolicy::IlFallback).is_ok()
            );
        }
        return Ok(0);
    }
    if cmd == "symbols" {
        let mut pdb = None;
        let mut embedded = false;
        let mut json = false;
        let mut sources = Vec::new();
        while !args.is_empty() {
            match args.remove(0).as_str(){
            "--pdb" if !args.is_empty()=>{if pdb.is_some()||embedded{return Err(Error::Host("select one PDB source".into()));}pdb=Some(args.remove(0));},
            "--embedded"=>{if pdb.is_some()||embedded{return Err(Error::Host("select one PDB source".into()));}embedded=true;},
            "--json"=>json=true,
            "--source" if args.len()>=2=>{let row=args.remove(0).parse::<u32>().map_err(|_|Error::Host("--source requires document row ID and path".into()))?;sources.push((row,args.remove(0)));},
            _=>return Err(Error::Host("symbols accepts FILE [--pdb FILE|--embedded] [--json] [--source DOCUMENT_ID FILE]".into())),
        }
        }
        let assembly =
            Assembly::parse_for_execution(&read_bounded(Path::new(&path), 128 * 1024 * 1024)?)?;
        let symbols = if embedded {
            PortablePdb::from_embedded(&assembly, &PdbLimits::default())?
        } else {
            let pdb = pdb
                .map(PathBuf::from)
                .unwrap_or_else(|| Path::new(&path).with_extension("pdb"));
            let symbols = PortablePdb::parse(&read_bounded(&pdb, PdbLimits::default().max_bytes)?)?;
            symbols.validate_for(&assembly)?;
            symbols
        };
        for (row, path) in sources {
            symbols.verify_document(
                row,
                &read_bounded(
                    Path::new(&path),
                    PdbLimits::default().max_embedded_source_bytes,
                )?,
            )?;
        }
        if json {
            println!("{}", symbols.to_json());
        } else {
            println!(
                "{} documents, {} method rows, {} state machines",
                symbols.documents.len(),
                symbols.methods.len(),
                symbols.state_machine_methods.len()
            );
            for document in &symbols.documents {
                println!(
                    "Document {}: {}{}",
                    document.row_id,
                    document.name,
                    if document.embedded_source.is_some() {
                        " (validated embedded source)"
                    } else {
                        ""
                    }
                );
            }
        }
        return Ok(0);
    }
    if cmd == "inspect" {
        if !args.is_empty() {
            return Err(Error::Host("inspect accepts one file path".into()));
        }
        let a = Assembly::parse(&std::fs::read(&path)?)?;
        if a.has_assembly_manifest {
            println!("{}", a.identity()?);
        } else {
            println!("{} (standalone netmodule)", a.name);
        }
        let info = a.framework_info()?;
        println!(
            "Declared target: {}",
            info.target_framework
                .as_ref()
                .map(|target| target.raw.as_str())
                .unwrap_or("unknown (no TargetFrameworkAttribute)")
        );
        println!("CLR metadata: {:?}; CLI header: {}.{}; PE machine: 0x{:04x}; PE magic: 0x{:04x}; CLI flags: 0x{:08x}",
            info.metadata_version, info.cli_runtime_version[0], info.cli_runtime_version[1], info.pe_machine, info.pe_magic, a.cli_flags);
        println!(
            "{} types, {} methods, {} fields",
            a.types.len(),
            a.methods.len(),
            a.fields.len()
        );
        for t in &a.types {
            println!(
                "{:08x} {} ({} methods)",
                t.token,
                a.type_name(t.token)?,
                t.methods.len()
            );
        }
        for reference in &a.references {
            println!("Reference: {}", reference.identity()?);
        }
        for exported in &a.exported_types {
            println!(
                "Exported type: {} -> 0x{:08x}{}",
                a.exported_type_name(exported.token)?,
                exported.implementation,
                if exported.is_forwarder() {
                    " (forwarder)"
                } else {
                    ""
                }
            );
        }
        return Ok(0);
    }
    let mut references = Vec::new();
    let mut probe = true;
    let mut json = false;
    let mut check = false;
    let mut bigint_float_mode = BigIntegerFloatMode::LegacyTruncate;
    let mut linq_integer_sum_mode = LinqIntegerSumMode::CoreClr8Vector256;
    let mut strong_name_policy = StrongNamePolicy::Skip;
    let mut strong_name_max_work = unity_clr::metadata::strong_name::DEFAULT_MAX_WORK;
    let mut deployment = cmd == "deployment";
    let mut deployment_options = DeploymentOptions::default();
    let mut pdb_path = None;
    let mut embedded_pdb = false;
    let mut diagnostics = false;
    let mut native_backtrace = false;
    while let Some(option) = args.first().map(String::as_str) {
        match option {
            "--deployment" => {
                args.remove(0);
                deployment = true;
            }
            "--deps-file" | "--runtimeconfig" | "--runtime-root" | "--probing-path" | "--rid" => {
                let name = args.remove(0);
                if args.is_empty() {
                    return Err(Error::Host(format!("{name} requires a value")));
                }
                let value = args.remove(0);
                deployment = true;
                match name.as_str() {
                    "--deps-file" => deployment_options.deps_file = Some(value.into()),
                    "--runtimeconfig" => deployment_options.runtime_config = Some(value.into()),
                    "--runtime-root" => deployment_options.runtime_roots.push(value.into()),
                    "--probing-path" => deployment_options.probing_paths.push(value.into()),
                    "--rid" => deployment_options.rid = value,
                    _ => unreachable!(),
                }
            }
            "--runtime-graph" => {
                args.remove(0);
                deployment = true;
                deployment_options.use_runtime_graph = true;
            }
            "--roll-forward-prerelease" => {
                args.remove(0);
                deployment = true;
                deployment_options.roll_forward_to_prerelease = true;
            }
            "--native-images" => {
                args.remove(0);
                if args.is_empty() {
                    return Err(Error::Host(
                        "--native-images requires reject or il-fallback".into(),
                    ));
                }
                deployment_options.native_images = match args.remove(0).as_str() {
                    "reject" => NativeImagePolicy::RejectNative,
                    "il-fallback" => NativeImagePolicy::IlFallback,
                    _ => {
                        return Err(Error::Host(
                            "--native-images requires reject or il-fallback".into(),
                        ))
                    }
                };
            }
            "--pdb" => {
                args.remove(0);
                if args.is_empty() || pdb_path.is_some() || embedded_pdb {
                    return Err(Error::Host("--pdb requires one symbol path".into()));
                }
                pdb_path = Some(args.remove(0));
            }
            "--embedded-pdb" => {
                args.remove(0);
                if pdb_path.is_some() || embedded_pdb {
                    return Err(Error::Host("select one PDB source".into()));
                }
                embedded_pdb = true;
            }
            "--diagnostics" => {
                args.remove(0);
                diagnostics = true;
            }
            "--native-backtrace" => {
                args.remove(0);
                diagnostics = true;
                native_backtrace = true;
            }
            "--bigint-float" => {
                if args.len() < 2 {
                    return Err(Error::Host(
                        "--bigint-float requires legacy or nearest-even".into(),
                    ));
                }
                args.remove(0);
                bigint_float_mode = match args.remove(0).as_str() {
                    "legacy" => BigIntegerFloatMode::LegacyTruncate,
                    "nearest-even" => BigIntegerFloatMode::NearestEven,
                    _ => {
                        return Err(Error::Host(
                            "--bigint-float requires legacy or nearest-even".into(),
                        ))
                    }
                };
            }
            "--linq-integer-sum-mode" => {
                if args.len() < 2 {
                    return Err(Error::Host(
                        "--linq-integer-sum-mode requires scalar, coreclr8-vector128 or coreclr8-vector256".into(),
                    ));
                }
                args.remove(0);
                linq_integer_sum_mode = match args.remove(0).as_str() {
                    "scalar" => LinqIntegerSumMode::Scalar,
                    "coreclr8-vector128" => LinqIntegerSumMode::CoreClr8Vector128,
                    "coreclr8-vector256" => LinqIntegerSumMode::CoreClr8Vector256,
                    _ => return Err(Error::Host(
                        "--linq-integer-sum-mode requires scalar, coreclr8-vector128 or coreclr8-vector256".into(),
                    )),
                };
            }
            "--reference" => {
                if args.len() < 2 {
                    return Err(Error::Host("--reference requires a path".into()));
                }
                args.remove(0);
                references.push(args.remove(0));
            }
            "--strong-name-policy" => {
                if args.len() < 2 {
                    return Err(Error::Host("--strong-name-policy requires skip|verify-if-present|require-verified".into()));
                }
                args.remove(0);
                strong_name_policy = args.remove(0).parse::<StrongNamePolicy>()
                    .map_err(|error| Error::Host(error.to_string()))?;
            }
            "--strong-name-max-work" => {
                if args.len() < 2 {
                    return Err(Error::Host("--strong-name-max-work requires an unsigned integer".into()));
                }
                args.remove(0);
                strong_name_max_work = args.remove(0).parse::<u64>()
                    .map_err(|_| Error::Host("--strong-name-max-work requires an unsigned integer".into()))?;
            }
            "--no-probe" => {
                args.remove(0);
                probe = false;
            }
            "--json" if matches!(cmd.as_str(), "compat" | "deployment") => {
                args.remove(0);
                json = true;
            }
            "--check" if cmd == "compat" => {
                args.remove(0);
                check = true;
            }
            "--" => {
                args.remove(0);
                break;
            }
            _ => break,
        }
    }
    if matches!(cmd.as_str(), "compat" | "deployment") && !args.is_empty() {
        return Err(Error::Host(format!("unknown compat argument {}", args[0])));
    }
    let mut config = RuntimeConfig::default();
    config.big_integer_float_mode = bigint_float_mode;
    config.linq_integer_sum_mode = linq_integer_sum_mode;
    config.strong_name_policy = strong_name_policy;
    config.strong_name_max_work = strong_name_max_work;
    config.gc_stress = std::env::var("UNITY_CLR_GC_STRESS").is_ok_and(|s| s == "1");
    config.max_steps = std::env::var("UNITY_CLR_MAX_STEPS")
        .ok()
        .map(|s| {
            s.parse::<u64>()
                .map_err(|_| Error::Host("invalid fuel budget".into()))
        })
        .transpose()?;
    let plan = if deployment {
        if deployment_options.runtime_roots.is_empty() {
            if let Some(root) = std::env::var_os("DOTNET_ROOT") {
                deployment_options.runtime_roots.push(root.into());
            }
        }
        Some(DeploymentPlan::resolve(&path, deployment_options.clone())?)
    } else {
        None
    };
    if cmd == "deployment" {
        let plan = plan.as_ref().unwrap();
        if json {
            println!("{}", plan.to_json());
        } else {
            println!("Entry: {}\nRID: {}", plan.entry.display(), plan.rid);
            for framework in &plan.frameworks {
                println!(
                    "Framework: {} {} at {}",
                    framework.name,
                    framework.version,
                    framework.directory.display()
                );
            }
            for asset in &plan.assets {
                println!(
                    "{} {} -> {}",
                    asset.kind.as_str(),
                    asset.package,
                    asset.path.display()
                );
            }
            for decision in &plan.decisions {
                println!("Decision: {decision}");
            }
        }
        return Ok(0);
    }
    let (mut vm, assembly, mut paths) = if let Some(plan) = &plan {
        let (vm, loaded) = plan.create_runtime(config, environment_resource_limits()?)?;
        (
            vm,
            loaded.entry,
            loaded.assemblies.into_iter().collect::<HashMap<_, _>>(),
        )
    } else {
        let mut vm = Runtime::with_config(config);
        vm.set_resource_limits(environment_resource_limits()?)?;
        let assembly = vm.load_file(&path)?;
        if cmd != "compat" {
            vm.assembly(assembly)?
                .native_image_info()?
                .enforce(deployment_options.native_images)?;
        }
        (
            vm,
            assembly,
            HashMap::from_iter([(assembly, PathBuf::from(&path))]),
        )
    };
    if let Some(pdb) = pdb_path {
        vm.attach_portable_pdb(
            assembly,
            &read_bounded(Path::new(&pdb), PdbLimits::default().max_bytes)?,
        )?;
    }
    if embedded_pdb {
        vm.attach_embedded_portable_pdb(assembly)?;
    }
    if matches!(cmd.as_str(), "run" | "invoke") {
        vm.configure_managed_application(assembly)?;
    }
    for path in references {
        let id = vm.load_file(&path)?;
        if cmd != "compat" {
            vm.assembly(id)?
                .native_image_info()?
                .enforce(deployment_options.native_images)?;
        }
        paths.insert(id, PathBuf::from(path));
    }
    let notes = if probe && !deployment {
        load_siblings(&mut vm, assembly, &mut paths)?
    } else {
        Vec::new()
    };
    if cmd != "compat" {
        for (_, image) in vm.assemblies() {
            image
                .native_image_info()?
                .enforce(deployment_options.native_images)?;
        }
    }
    match cmd.as_str() {
        "compat" => {
            let mut report = vm.compatibility_report(assembly)?;
            for (id, note) in notes {
                report.add_finding(id, Severity::Warning, "probe-rejected", note);
            }
            if json {
                println!("{}", report.to_json());
            } else {
                print!("{report}");
            }
            return Ok(if check && report.has_blockers() { 2 } else { 0 });
        }
        "invoke" => {
            for (_, note) in notes {
                eprintln!("dependency probe: {note}");
            }
            if args.len() < 2 {
                return Err(Error::Host("invoke requires TYPE METHOD".into()));
            }
            let ty = args.remove(0);
            let method = args.remove(0);
            let values = args
                .iter()
                .map(|s| {
                    s.parse::<i32>()
                        .map(Value::I32)
                        .map_err(|_| Error::Host(format!("not an int32: {s}")))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let result = if diagnostics {
                match vm.invoke_static_diagnostic(assembly, &ty, &method, &values, native_backtrace)
                {
                    Ok(result) => result,
                    Err(error) => {
                        eprintln!("{}", error.to_json());
                        return Ok(1);
                    }
                }
            } else {
                vm.invoke_static(assembly, &ty, &method, &values)?
            };
            // Convert the result while its context still owns the domain.
            // Waiting can run another guest thread and collect unrooted values.
            let result = match result {
                None => "0".to_string(),
                Some(Value::I32(n)) => n.to_string(),
                Some(Value::I64(n)) => n.to_string(),
                Some(Value::NativeInt(n)) => n.to_string(),
                Some(Value::F32(n)) => n.to_string(),
                Some(Value::F64(n)) => n.to_string(),
                Some(Value::Object(o)) => vm.get_string(o)?,
                Some(v) => format!("{v:?}"),
            };
            vm.wait_for_foreground_threads()?;
            print!("{}", vm.output());
            println!("{result}");
        }
        "run" => {
            for (_, note) in notes {
                eprintln!("dependency probe: {note}");
            }
            let exit = if diagnostics {
                match vm.invoke_entry_point_diagnostic(assembly, &args, native_backtrace) {
                    Ok(code) => code,
                    Err(error) => {
                        eprintln!("{}", error.to_json());
                        return Ok(1);
                    }
                }
            } else {
                vm.invoke_entry_point(assembly, &args)?
            };
            vm.wait_for_foreground_threads()?;
            print!("{}", vm.output());
            return Ok(exit);
        }
        _ => return Err(Error::Host(format!("unknown command {cmd}"))),
    }
    Ok(0)
}

// Explicit, bounded filesystem probing for the CLI. This does not implement a
// GAC, .deps.json, runtimeconfig roll-forward, package search, or remote download.
// Candidates must have the requested identity; a same-name DLL is insufficient.
fn load_siblings(
    vm: &mut Runtime,
    root: usize,
    paths: &mut HashMap<usize, PathBuf>,
) -> Result<Vec<(usize, String)>, Error> {
    let mut pending = VecDeque::from([root]);
    let mut seen = HashSet::new();
    let mut notes = Vec::new();
    while let Some(id) = pending.pop_front() {
        if !seen.insert(id) {
            continue;
        }
        let parent = paths
            .get(&id)
            .and_then(|path| path.parent())
            .unwrap_or(Path::new("."))
            .to_path_buf();
        for reference in vm.assembly(id)?.references.clone() {
            if let Ok(binding) = vm.resolve_assembly_reference(id, reference.token) {
                if let Some(target) = binding.assembly_id() {
                    pending.push_back(target);
                }
                continue;
            }
            let requested = reference.identity()?;
            let components: Vec<_> = Path::new(&reference.name).components().collect();
            if components.len() != 1
                || !matches!(components[0], Component::Normal(_))
                || reference.name.contains(['/', '\\', ':'])
            {
                notes.push((
                    id,
                    format!("Refused a non-filename assembly name: {}", reference.name),
                ));
                continue;
            }
            for extension in ["dll", "exe"] {
                let candidate = parent.join(format!("{}.{extension}", reference.name));
                if !candidate.is_file() {
                    continue;
                }
                let result = (|| {
                    let origin = std::fs::canonicalize(&candidate)?;
                    let bytes = std::fs::read(&origin)?;
                    let actual = Assembly::parse_for_execution(&bytes)?.identity()?;
                    if actual != requested {
                        return Err(Error::TypeLoad(format!(
                            "requested [{requested}], candidate contains [{actual}]"
                        )));
                    }
                    vm.load_assembly_with_origin(&bytes, origin)
                })();
                match result {
                    Ok(target) => {
                        paths.insert(target, candidate);
                        pending.push_back(target);
                        break;
                    }
                    Err(error) => notes.push((id, format!("{}: {error}", candidate.display()))),
                }
            }
        }
    }
    Ok(notes)
}
