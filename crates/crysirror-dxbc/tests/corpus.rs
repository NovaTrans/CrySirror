// SPDX-License-Identifier: MPL-2.0
//! Translate every DXBC program under DXBC_CORPUS (recursively) and validate
//! the WGSL with naga. Programs of stages WebGPU lacks are counted apart.
use std::collections::{BTreeMap, HashSet};

fn files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            files(&p, out);
        } else if p.extension().is_some_and(|x| x == "dxbc") {
            out.push(p);
        }
    }
}

#[test]
#[ignore = "set DXBC_CORPUS to a directory of .dxbc programs"]
fn corpus_translates_and_validates() {
    let root = std::path::PathBuf::from(std::env::var_os("DXBC_CORPUS").expect("DXBC_CORPUS"));
    let mut paths = Vec::new();
    files(&root, &mut paths);
    paths.sort();
    let mut seen = HashSet::new();
    let (mut ok, mut stage_unsupported) = (0, 0);
    let mut failures: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut unsupported: BTreeMap<String, usize> = BTreeMap::new();
    for p in &paths {
        let bytes = std::fs::read(p).unwrap();
        if !seen.insert(bytes.get(20..).map(<[u8]>::to_vec).unwrap_or_default()) {
            continue;
        }
        let result = (|| -> anyhow::Result<()> {
            let shader = crysirror_dxbc::Shader::parse(&bytes)?;
            let t = shader.to_wgsl(0, &Default::default())?;
            let module = naga::front::wgsl::parse_str(&t.wgsl).map_err(|e| anyhow::anyhow!("wgsl: {}", e.emit_to_string(&t.wgsl)))?;
            naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
                .validate(&module)
                .map_err(|e| anyhow::anyhow!("validate: {}", e.emit_to_string(&t.wgsl)))?;
            Ok(())
        })();
        match result {
            Ok(()) => ok += 1,
            Err(e) if format!("{e:#}").contains("unsupported:") => {
                stage_unsupported += 1;
                *unsupported.entry(format!("{e:#}").split("unsupported:").nth(1).unwrap_or("").trim().chars().take(80).collect::<String>()).or_insert(0) += 1;
            }
            Err(e) => {
                let msg = format!("{e:#}");
                let key: String = msg.lines().next().unwrap_or("").chars().take(120).collect();
                let entry = failures.entry(key).or_insert((0, p.display().to_string()));
                entry.0 += 1;
            }
        }
    }
    let failed: usize = failures.values().map(|v| v.0).sum();
    eprintln!("unique programs {}: {ok} valid, {failed} failed, {stage_unsupported} need features WebGPU lacks", seen.len());
    for (k, n) in &unsupported {
        eprintln!("  unsupported {n:5} {k}");
    }
    let mut sorted: Vec<_> = failures.into_iter().collect();
    sorted.sort_by(|a, b| b.1.0.cmp(&a.1.0));
    for (k, (n, example)) in sorted.iter().take(25) {
        eprintln!("{n:6} {k}  e.g. {example}");
    }
    assert_eq!(failed, 0);
}
