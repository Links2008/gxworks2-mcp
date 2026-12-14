//! Read file metadata only. Neither the DLL loader nor the compiler bridge is used here.
use crate::{
    fingerprints::{matched, PROFILES},
    Result,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};

fn candidates() -> Vec<PathBuf> {
    let mut roots = BTreeMap::new();
    #[cfg(windows)]
    {
        use winreg::{
            enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY},
            RegKey,
        };
        let machine = RegKey::predef(HKEY_LOCAL_MACHINE);
        for view in [KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
            let Ok(products) = machine.open_subkey_with_flags(
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
                KEY_READ | view,
            ) else {
                continue;
            };
            for name in products.enum_keys().flatten() {
                let Ok(product) = products.open_subkey_with_flags(name, KEY_READ | view) else {
                    continue;
                };
                if product
                    .get_value::<String, _>("DisplayName")
                    .ok()
                    .as_deref()
                    != Some("GX Works2")
                {
                    continue;
                }
                let Ok(dir) = product.get_value::<String, _>("InstallLocation") else {
                    continue;
                };
                let path = PathBuf::from(dir.trim_end_matches(['\\', '/']));
                if path.is_absolute() && path.is_dir() {
                    roots.insert(path.to_string_lossy().to_lowercase(), path);
                }
            }
        }
    }
    roots.into_values().collect()
}

fn select(explicit: &str, environment: Option<PathBuf>, choices: &[PathBuf]) -> Result<PathBuf> {
    let root =
        if !explicit.is_empty() {
            PathBuf::from(explicit)
        } else if let Some(path) = environment.filter(|p| !p.as_os_str().is_empty()) {
            path
        } else {
            match choices {
                [single] => single.clone(),
                [] => return Err("未找到 GX Works2，请指定安装根目录".into()),
                _ => return Err(
                    "检测到多套 GX Works2，请通过 installation_root 或 GXWORKS2_INSTALL_ROOT 选择"
                        .into(),
                ),
            }
        };
    if !root.is_absolute() {
        return Err("GX Works2 安装根目录须为绝对路径".into());
    }
    Ok(root)
}
pub(crate) fn installation(explicit: &str) -> Result<PathBuf> {
    select(
        explicit,
        env::var_os("GXWORKS2_INSTALL_ROOT").map(PathBuf::from),
        &candidates(),
    )
}

#[cfg(windows)]
fn version(path: &Path) -> Option<String> {
    use std::{os::windows::ffi::OsStrExt, ptr};
    #[link(name = "version")]
    extern "system" {
        fn GetFileVersionInfoSizeW(name: *const u16, handle: *mut u32) -> u32;
        fn GetFileVersionInfoW(name: *const u16, handle: u32, len: u32, data: *mut u8) -> i32;
        fn VerQueryValueW(
            data: *const u8,
            key: *const u16,
            out: *mut *const u32,
            len: *mut u32,
        ) -> i32;
    }
    let path: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // The version API copies VS_FIXEDFILEINFO into this buffer. The pointer is used only while it lives.
    unsafe {
        let len = GetFileVersionInfoSizeW(path.as_ptr(), ptr::null_mut());
        if !(52..=4_194_304).contains(&len) {
            return None;
        }
        let mut data = vec![0u8; len as usize];
        if GetFileVersionInfoW(path.as_ptr(), 0, len, data.as_mut_ptr()) == 0 {
            return None;
        }
        let mut ptr = ptr::null();
        let mut n = 0;
        if VerQueryValueW(data.as_ptr(), [92u16, 0].as_ptr(), &mut ptr, &mut n) == 0
            || n < 52
            || ptr.is_null()
        {
            return None;
        }
        if ptr.read_unaligned() != 0xfeef04bd {
            return None;
        }
        let ms = ptr.add(2).read_unaligned();
        let ls = ptr.add(3).read_unaligned();
        Some(format!(
            "{}.{}.{}.{}",
            ms >> 16,
            ms & 65535,
            ls >> 16,
            ls & 65535
        ))
    }
}
#[cfg(not(windows))]
fn version(_: &Path) -> Option<String> {
    None
}

fn architecture(data: &[u8]) -> Option<&'static str> {
    if data.get(..2)? != b"MZ" {
        return None;
    }
    let offset = u32::from_le_bytes(data.get(60..64)?.try_into().ok()?) as usize;
    let header = data.get(offset..)?.get(..6)?;
    if &header[..4] != b"PE\0\0" {
        return None;
    }
    match u16::from_le_bytes([header[4], header[5]]) {
        0x14c => Some("x86"),
        0x8664 => Some("x64"),
        _ => None,
    }
}

fn editor_profile(family: &str) -> Option<&'static str> {
    match family {
        "1.615" => Some("gxw2-1615-editor"),
        "1.620" => Some("gxw2-1620-editor"),
        "1.635" => Some("gxw2-1635-editor"),
        _ => None,
    }
}

fn scan(root: &Path) -> Value {
    let reference = &PROFILES[0];
    let mut libraries:Vec<_>=reference.libs.iter().map(|library|{
        let path=root.join(library.path);
        let mut row=json!({"path":path,"component":library.path.rsplit('/').next(),"expectedSha256":library.sha256});
        match fs::read(&path){
            Ok(bytes)=>{
                row["actualSha256"]=json!(gxw_reader::project::sha(&bytes));
                row["fileVersion"]=json!(version(&path));
                row["architecture"]=json!(architecture(&bytes));
                row["status"]=json!(if row["actualSha256"]==library.sha256{"match"}else{"mismatch"});
            }
            Err(e)=>row["status"]=json!(if e.kind()==std::io::ErrorKind::NotFound{"missing"}else{"unreadable"}),
        }
        row
    }).collect();
    let hashes: Vec<_> = libraries
        .iter()
        .map(|l| l["actualSha256"].as_str().unwrap_or(""))
        .collect();
    let profile = matched(&hashes);
    if let Some(profile) = profile {
        for (row, lib) in libraries.iter_mut().zip(profile.libs) {
            row["expectedSha256"] = json!(lib.sha256);
            row["status"] = json!("match");
        }
    }
    let observed = libraries[1]["fileVersion"].as_str();
    let family = match observed
        .map(|s| s.split('.').take(2).collect::<Vec<_>>().join("."))
        .as_deref()
    {
        Some("1.615") => "1.615",
        Some("1.620") => "1.620",
        Some("1.635") => "1.635",
        Some(_) => "other",
        None => "unknown",
    };
    let editor = root.join("GPPW2/GD2.exe");
    let editor_version = version(&editor);
    let editor_hash = fs::read(&editor)
        .ok()
        .map(|raw| gxw_reader::project::sha(&raw));
    let consistent = observed.is_some()
        && editor_version.as_deref() == observed
        && libraries.iter().all(|v| v["architecture"] == "x86")
        && libraries
            .iter()
            .skip(1)
            .all(|v| v["fileVersion"].as_str() == observed);
    let registered = candidates().iter().any(|p| {
        p.canonicalize()
            .ok()
            .zip(root.canonicalize().ok())
            .is_some_and(|(a, b)| a == b)
    });
    let probe = editor_profile(family);
    let ready = profile.is_some();
    let eligible = consistent && registered && probe.is_some();
    let mode = if ready {
        "verified_native"
    } else if eligible {
        "editor_test_only"
    } else {
        "offline_only"
    };
    json!({"root":root,"verifiedProfile":profile.unwrap_or(reference).workspace_version,"detectedVersion":observed,
        "family":family,"matchedProfile":profile.map(|p|p.id),
        "editorVersion":editor_version,"editorSha256":editor_hash,"registered":registered,"editorProfile":probe,
        "componentsConsistent":consistent,"editorTestEligible":eligible,"mode":mode,
        "capabilities":{"offlineRead":true,"offlinePreview":true,"ladderSourceCopy":true,"nativeCompile":ready,
            "nativeSfcSave":ready,"editorRoundTripTest":eligible},"adapter":profile.map(|p|p.adapter),
        "verifiedCompiler":profile.map(|p|p.compiler_version),"maxSfcBlocks":profile.map(|p|p.max_blocks),
        "ready":ready,"libraries":libraries,"status":if ready{"matched"}else{"unverified_components"}})
}

pub(crate) fn preflight(explicit: &str) -> Value {
    let choices = candidates();
    let environment = env::var_os("GXWORKS2_INSTALL_ROOT").map(PathBuf::from);
    let mut report = match select(explicit, environment, &choices) {
        Ok(root) => scan(&root),
        Err(error) => {
            json!({"ready":false,"error":error,"verifiedProfile":PROFILES[0].workspace_version,
            "libraries":[],"matchedProfile":null,"status":if choices.len()>1 && explicit.is_empty(){"selection_required"}else{"unavailable"}})
        }
    };
    report["candidates"] = json!(choices);
    report["nativeProcessCount"] = json!(0);
    report
}
pub(crate) fn portable(explicit: &str) -> Value {
    let status = preflight(explicit);
    let mut reports = vec![];
    if status["status"] == "selection_required" {
        for path in candidates() {
            reports.push(scan(&path));
        }
    } else {
        reports.push(status.clone());
    }
    for item in &mut reports {
        for key in ["root", "candidates", "error"] {
            item.as_object_mut().unwrap().remove(key);
        }
        if item["ready"] != true {
            item["referenceProfile"] = item["verifiedProfile"].take();
            item["verifiedProfile"] = Value::Null;
        }
        if let Some(rows) = item["libraries"].as_array_mut() {
            for row in rows {
                row.as_object_mut().unwrap().remove("path");
            }
        }
    }
    json!({"schema":1,"tool":"gxworks2-diagnose","status":status["status"],"ready":status["ready"],
        "nativeProcessCount":0,"offlineRead":true,"installations":reports})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn candidate_families_do_not_grant_native_access() {
        for family in ["1.615", "1.635"] {
            assert!(editor_profile(family).is_some());
            assert!(PROFILES
                .iter()
                .all(|p| !p.workspace_version.starts_with(family)));
        }
        assert_eq!(editor_profile("1.636"), None);
        assert_eq!(editor_profile("1.620"), Some("gxw2-1620-editor"));
    }
    #[test]
    fn no_implicit_choice_or_fallback() {
        let a = std::env::temp_dir();
        let b = a.join("second");
        assert!(select("", None, &[a.clone(), b.clone()]).is_err());
        assert_eq!(select("", Some(a.clone()), &[b.clone()]).unwrap(), a);
        assert_eq!(select(b.to_str().unwrap(), Some(a), &[]).unwrap(), b);
        assert!(select("relative", None, &[b]).is_err());
    }
    #[test]
    fn rejects_mixed_or_incomplete_fingerprints() {
        let mut hashes = PROFILES[0].libs.map(|l| l.sha256);
        assert!(matched(&hashes).is_some());
        assert!(matched(&hashes[..3]).is_none());
        hashes.swap(1, 2);
        assert!(matched(&hashes).is_none());
        assert!(architecture(b"MZ").is_none());
    }
    #[test]
    fn private_folders_are_not_serialized() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join(PROFILES[0].libs[0].path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, b"fixture").unwrap();
        let report = portable(d.path().to_str().unwrap());
        assert_eq!(report["ready"], false);
        assert_eq!(
            report["installations"][0]["libraries"][0]["status"],
            "mismatch"
        );
        assert!(!report
            .to_string()
            .contains(d.path().file_name().unwrap().to_str().unwrap()));
    }
}
