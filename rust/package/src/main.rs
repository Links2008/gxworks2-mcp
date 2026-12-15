use std::{
    env,
    error::Error,
    fs,
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn add(zip: &mut ZipWriter<&mut fs::File>, name: &str, source: &Path) -> Result<()> {
    zip.start_file(
        name,
        SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
    )?;
    io::copy(&mut fs::File::open(source)?, zip)?;
    Ok(())
}

fn dependency_notices(repo: &Path) -> Result<std::collections::BTreeMap<String, Vec<u8>>> {
    let mut files = std::collections::BTreeMap::new();
    let mut packages = std::collections::BTreeMap::new();
    for (name, target) in [
        ("server", "x86_64-pc-windows-msvc"),
        ("native-host", "x86_64-pc-windows-msvc"),
        ("native-bridge", "i686-pc-windows-msvc"),
        ("simulator", "i686-pc-windows-msvc"),
    ] {
        let metadata = std::process::Command::new("cargo")
            .args([
                "metadata",
                "--locked",
                "--format-version",
                "1",
                "--filter-platform",
                target,
                "--manifest-path",
            ])
            .arg(repo.join("rust").join(name).join("Cargo.toml"))
            .output()?;
        if !metadata.status.success() {
            return Err(String::from_utf8_lossy(&metadata.stderr).to_string().into());
        }
        let value: serde_json::Value = serde_json::from_slice(&metadata.stdout)?;
        for p in value["packages"]
            .as_array()
            .ok_or("invalid cargo metadata")?
        {
            if p["source"].is_null() {
                continue;
            }
            let id = format!(
                "{}-{}",
                p["name"].as_str().ok_or("missing package name")?,
                p["version"].as_str().ok_or("missing version")?
            );
            if packages.contains_key(&id) {
                continue;
            }
            packages.insert(
                id.clone(),
                serde_json::json!({"license":p["license"],"repository":p["repository"]}),
            );
            let manifest = Path::new(p["manifest_path"].as_str().ok_or("missing manifest")?);
            let root = manifest.parent().ok_or("invalid manifest")?;
            for entry in fs::read_dir(root)? {
                let entry = entry?;
                let filename = entry.file_name();
                let filename = filename.to_string_lossy();
                let upper = filename.to_uppercase();
                if entry.file_type()?.is_file()
                    && ["LICENSE", "LICENCE", "COPYING", "NOTICE"]
                        .iter()
                        .any(|p| upper.starts_with(p))
                {
                    files.insert(format!("licenses/{id}/{filename}"), fs::read(entry.path())?);
                }
            }
        }
    }
    files.insert(
        "licenses/packages.json".into(),
        serde_json::to_vec_pretty(&packages)?,
    );
    Ok(files)
}

fn stage_archive(
    main: &Path,
    bridge: &Path,
    simulator: &Path,
    diagnostic: &Path,
    target: &Path,
    notices: &std::collections::BTreeMap<String, Vec<u8>>,
) -> Result<NamedTempFile> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let dir = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut staged = NamedTempFile::new_in(dir)?;
    {
        let mut zip = ZipWriter::new(staged.as_file_mut());
        add(&mut zip, "gxworks2-mcp.exe", main)?;
        add(&mut zip, "gxworks2-native-bridge.exe", bridge)?;
        add(&mut zip, "gxworks2-simulator-worker.exe", simulator)?;
        add(&mut zip, "gxworks2-diagnose.exe", diagnostic)?;
        add(&mut zip, "LICENSE", &repo.join("LICENSE"))?;
        add(&mut zip, "README.md", &repo.join("rust/README.md"))?;
        add(
            &mut zip,
            "TEST-COVERAGE.md",
            &repo.join("rust/tests-coverage.md"),
        )?;
        for entry in fs::read_dir(repo.join("third-party"))? {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                add(
                    &mut zip,
                    &format!("third-party/{}", entry.file_name().to_string_lossy()),
                    &entry.path(),
                )?;
            }
        }
        for (name, data) in notices {
            zip.start_file(
                name.as_str(),
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
            )?;
            zip.write_all(data)?;
        }
        zip.finish()?;
    }
    staged.as_file_mut().flush()?;
    staged.as_file_mut().seek(SeekFrom::Start(0))?;
    {
        let mut zip = ZipArchive::new(staged.as_file_mut())?;
        for i in 0..zip.len() {
            io::copy(&mut zip.by_index(i)?, &mut io::sink())?;
        }
    }
    staged.as_file_mut().sync_all()?;
    Ok(staged)
}

fn check_machine(path: &Path, expected: u16) -> Result<()> {
    let mut f = fs::File::open(path)?;
    let mut dos = [0; 64];
    f.read_exact(&mut dos)?;
    if &dos[..2] != b"MZ" {
        return Err("not a Windows executable".into());
    }
    let at = u32::from_le_bytes(dos[60..].try_into()?);
    f.seek(SeekFrom::Start(at.into()))?;
    let mut header = [0; 6];
    f.read_exact(&mut header)?;
    if &header[..4] != b"PE\0\0" || u16::from_le_bytes([header[4], header[5]]) != expected {
        return Err(format!("unexpected PE architecture: {}", path.display()).into());
    }
    Ok(())
}

fn run_cargo(
    repo: &Path,
    build_dir: &Path,
    name: &str,
    target: &str,
    arguments: &[&str],
    unpacked_exe: Option<&Path>,
) -> Result<()> {
    let manifest = repo.join("rust").join(name).join("Cargo.toml");
    let mut cmd = std::process::Command::new("cargo");
    cmd.args(arguments)
        .args(["--locked", "--manifest-path"])
        .arg(manifest)
        .args(["--target", target, "--target-dir"])
        .arg(build_dir);
    cmd.env_remove("GXWORKS2_TEST_EXE");
    if let Some(exe) = unpacked_exe {
        cmd.env("GXWORKS2_TEST_EXE", exe)
            .env_remove("GXWORKS2_NATIVE_BRIDGE")
            .env_remove("GXWORKS2_SIMULATOR_WORKER");
    } else {
        let bridge = build_dir.join("i686-pc-windows-msvc/release/gxworks2-native-bridge.exe");
        if bridge.is_file() {
            cmd.env("GXWORKS2_NATIVE_BRIDGE", &bridge);
        }
        let worker = build_dir.join("i686-pc-windows-msvc/release/gxworks2-simulator-worker.exe");
        if worker.is_file() {
            cmd.env("GXWORKS2_SIMULATOR_WORKER", worker);
        }
    }
    if arguments.first() == Some(&"test") {
        let native_cases = name == "native-host"
            && env::var_os("GXWORKS2_LADDER_NATIVE_TEST_ROOT").is_some()
            && env::var_os("GXWORKS2_SFC_TEST_TEMPLATE").is_some();
        let gxw_cases = name == "gxw"
            && env::var_os("GXW_REAL_Q_DIR").is_some()
            && env::var_os("GXW_SFC_SAMPLE").is_some();
        let stdio_native =
            name == "server" && env::var_os("GXWORKS2_LADDER_NATIVE_TEST_ROOT").is_some();
        cmd.arg("--");
        if arguments
            .iter()
            .any(|argument| matches!(*argument, "isolated_desktop" | "observe_virtual_cpu"))
        {
            cmd.args(["--ignored", "--exact"]);
        } else if native_cases || gxw_cases || stdio_native {
            cmd.arg("--include-ignored");
            if native_cases {
                // These use a separate, explicitly selected backend and the compatibility kit.
                cmd.args(["--skip", "editor_real_"]);
            }
            if native_cases && env::var_os("GXW_MULTIBLOCK_SAMPLE").is_none() {
                cmd.args(["--skip", "existing_multi_block_"]);
            }
            if native_cases && env::var_os("GXW_EMPTY_CHARTS").is_none() {
                cmd.args(["--skip", "populate_native_charts"]);
            }
        }
        cmd.arg("--test-threads=1");
    }
    let status = cmd.status()?;
    if !status.success() {
        return Err(format!("cargo {arguments:?} failed for {name}: {status}").into());
    }
    Ok(())
}

fn release(repo: &Path, target: &Path) -> Result<()> {
    let x64 = "x86_64-pc-windows-msvc";
    let x86 = "i686-pc-windows-msvc";
    let build_dir = env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| repo.join("rust/target"));
    let build_dir = env::current_dir()?.join(build_dir);
    if target.exists() {
        return Err("output archive already exists".into());
    }
    run_cargo(
        repo,
        &build_dir,
        "native-bridge",
        x86,
        &["build", "--release"],
        None,
    )?;
    run_cargo(
        repo,
        &build_dir,
        "simulator",
        x86,
        &["build", "--release", "--bin", "gxworks2-simulator-worker"],
        None,
    )?;
    for (name, arch) in [
        ("gxw", x64),
        ("author", x64),
        ("native-bridge", x86),
        ("native-host", x64),
        ("desktop", x64),
        ("simulator", x64),
        ("simulator", x86),
        ("server", x64),
        ("package", x64),
    ] {
        run_cargo(repo, &build_dir, name, arch, &["test"], None)?;
    }
    if env::var_os("GXW_UI_TEST_EXE").is_some() {
        run_cargo(
            repo,
            &build_dir,
            "desktop",
            x64,
            &["test", "--test", "isolated", "isolated_desktop"],
            None,
        )?;
    }
    if env::var_os("GXW_SIM_TEST_EXE").is_some() {
        run_cargo(
            repo,
            &build_dir,
            "simulator",
            x64,
            &["test", "--test", "isolated", "observe_virtual_cpu"],
            None,
        )?;
    }
    run_cargo(
        repo,
        &build_dir,
        "server",
        x64,
        &["build", "--release"],
        None,
    )?;
    run_cargo(
        repo,
        &build_dir,
        "native-host",
        x64,
        &["build", "--release", "--bin", "gxworks2-diagnose"],
        None,
    )?;
    let diagnostic = build_dir.join(x64).join("release/gxworks2-diagnose.exe");
    check_machine(&diagnostic, 0x8664)?;
    let main = build_dir.join(x64).join("release/gxworks2-mcp.exe");
    let bridge = build_dir
        .join(x86)
        .join("release/gxworks2-native-bridge.exe");
    let worker = build_dir
        .join(x86)
        .join("release/gxworks2-simulator-worker.exe");
    check_machine(&main, 0x8664)?;
    check_machine(&bridge, 0x014c)?;
    check_machine(&worker, 0x014c)?;
    let mut staged = stage_archive(
        &main,
        &bridge,
        &worker,
        &diagnostic,
        target,
        &dependency_notices(repo)?,
    )?;
    let unpacked = tempfile::Builder::new()
        .prefix("ZIP 解压验收 ")
        .tempdir_in(&build_dir)?;
    {
        let mut zip = ZipArchive::new(staged.as_file_mut())?;
        for name in [
            "gxworks2-mcp.exe",
            "gxworks2-native-bridge.exe",
            "gxworks2-simulator-worker.exe",
            "gxworks2-diagnose.exe",
        ] {
            io::copy(
                &mut zip.by_name(name)?,
                &mut fs::File::create_new(unpacked.path().join(name))?,
            )?;
        }
    }
    let diagnosis = std::process::Command::new(unpacked.path().join("gxworks2-diagnose.exe"))
        .arg("--stdout")
        .output()?;
    if !diagnosis.status.success()
        || serde_json::from_slice::<serde_json::Value>(&diagnosis.stdout)?["nativeProcessCount"]
            != 0
    {
        return Err("diagnostic smoke test failed".into());
    }
    // Exercise the exact packaged MCP with no adjacent samples or compatibility executable.
    let compat = std::process::Command::new(unpacked.path().join("gxworks2-mcp.exe"))
        .args(["compat-test", "--offline"])
        .current_dir(unpacked.path())
        .output()?;
    let report = fs::read_dir(unpacked.path())?
        .filter_map(|e| e.ok())
        .find(|e| e.file_name().to_string_lossy().starts_with("GX-compat-"))
        .ok_or("missing embedded compatibility report")?;
    let data: serde_json::Value = serde_json::from_slice(&fs::read(report.path())?)?;
    if !compat.status.success()
        || data["suite"] != "gxw2-compat-4"
        || data["finished"] != true
        || data["cases"].as_array().is_none_or(|rows| {
            rows.len() != 4 || rows.iter().any(|r| r["result"] != "offline_pass")
        })
    {
        return Err("embedded offline self-test failed".into());
    }
    eprintln!("Testing the extracted release executables");
    run_cargo(
        repo,
        &build_dir,
        "server",
        x64,
        &["test", "--test", "stdio", "--test", "sse"],
        Some(&unpacked.path().join("gxworks2-mcp.exe")),
    )?;
    staged.persist_noclobber(target)?;
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<PathBuf> = env::args_os().skip(1).map(PathBuf::from).collect();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    if let [operation, target] = args.as_slice() {
        if operation == Path::new("release") {
            return release(repo, target);
        }
    }
    let [main, bridge, simulator, target] = args.as_slice() else {
        return Err(
            "usage: gx-package <x64-mcp.exe> <x86-bridge.exe> <x86-simulator.exe> <new.zip>".into(),
        );
    };
    check_machine(main, 0x8664)?;
    check_machine(bridge, 0x014c)?;
    check_machine(simulator, 0x014c)?;
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let diagnostic = main.with_file_name("gxworks2-diagnose.exe");
    check_machine(&diagnostic, 0x8664)?;
    stage_archive(
        main,
        bridge,
        simulator,
        &diagnostic,
        target,
        &dependency_notices(repo)?,
    )?
    .persist_noclobber(target)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archive_roundtrip_and_existing_file_protection() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a");
        let b = d.path().join("b");
        let out = d.path().join("demo.zip");
        fs::write(&a, b"main").unwrap();
        fs::write(&b, b"bridge").unwrap();
        stage_archive(&a, &b, &b, &a, &out, &Default::default())
            .unwrap()
            .persist_noclobber(&out)
            .unwrap();
        let first = fs::read(&out).unwrap();
        assert!(
            stage_archive(&b, &a, &b, &a, &out, &Default::default())
                .unwrap()
                .persist_noclobber(&out)
                .is_err()
        );
        assert_eq!(first, fs::read(&out).unwrap());
        let mut zip = ZipArchive::new(io::Cursor::new(first)).unwrap();
        let mut data = String::new();
        zip.by_name("gxworks2-native-bridge.exe")
            .unwrap()
            .read_to_string(&mut data)
            .unwrap();
        assert_eq!(data, "bridge");
    }
}
