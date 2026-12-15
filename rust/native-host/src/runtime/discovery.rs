//! Inspect files and menu resources without executing vendor code or opening a project.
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

fn product_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower
        .match_indices("gx works2")
        .any(|(at, part)| !lower[at + part.len()..].starts_with(|c: char| c.is_ascii_digit()))
}

fn normalize(path: PathBuf) -> PathBuf {
    let dir = if path
        .file_name()
        .is_some_and(|s| s.eq_ignore_ascii_case("GD2.exe"))
    {
        path.parent().unwrap_or(&path)
    } else {
        &path
    };
    if dir
        .file_name()
        .is_some_and(|s| s.eq_ignore_ascii_case("GPPW2"))
    {
        if let Some(parent) = dir.parent() {
            if complete_root(parent) {
                return parent.to_owned();
            }
        }
    }
    dir.to_owned()
}

fn complete_root(path: &Path) -> bool {
    path.is_absolute()
        && path.join("GPPW2/GD2.exe").is_file()
        && path.join("DNaviZero").is_dir()
        && path.join("Easysocket").is_dir()
}

fn candidates() -> Vec<PathBuf> {
    let mut roots = BTreeMap::new();
    #[cfg(windows)]
    {
        use winreg::{
            enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY},
            RegKey,
        };
        let machine = RegKey::predef(HKEY_LOCAL_MACHINE);
        let mut register = |value: String| {
            let path = normalize(PathBuf::from(value.trim().trim_matches('"')));
            if complete_root(&path) {
                let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
                roots.insert(canonical.to_string_lossy().to_lowercase(), path);
            }
        };
        for view in [KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
            for (key, field) in [
                (
                    r"SOFTWARE\MITSUBISHI\SWnDN-GPPW2\CurrentVersion",
                    "InstallPath",
                ),
                (r"SOFTWARE\MITSUBISHI\SWnDN-GPPW2\App", "File Location"),
            ] {
                if let Ok(value) = machine
                    .open_subkey_with_flags(key, KEY_READ | view)
                    .and_then(|k| k.get_value::<String, _>(field))
                {
                    register(value);
                }
            }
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
                if !product
                    .get_value::<String, _>("DisplayName")
                    .is_ok_and(|s| product_name(&s))
                {
                    continue;
                }
                let Ok(dir) = product.get_value::<String, _>("InstallLocation") else {
                    continue;
                };
                register(dir);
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
    Ok(normalize(root))
}
pub(crate) fn installation(explicit: &str) -> Result<PathBuf> {
    select(
        explicit,
        env::var_os("GXWORKS2_INSTALL_ROOT").map(PathBuf::from),
        &candidates(),
    )
}

#[cfg(windows)]
pub(crate) fn version(path: &Path) -> Option<String> {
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
pub(crate) fn version(_: &Path) -> Option<String> {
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
        _ if family
            .strip_prefix("1.")
            .is_some_and(|n| n.len() == 3 && n.bytes().all(|c| c.is_ascii_digit())) =>
        {
            Some("gxw2-1xx-editor-candidate")
        }
        _ => None,
    }
}

fn family_of(version: &str) -> Option<&str> {
    let (major, rest) = version.split_once('.')?;
    let (minor, _) = rest.split_once('.')?;
    Some(&version[..major.len() + 1 + minor.len()])
}

fn patch_component(editor: Option<&str>, component: &Value) -> bool {
    component
        .as_str()
        .and_then(family_of)
        .is_some_and(|family| {
            editor_profile(family).is_some()
                && editor.is_some_and(|target| editor_profile(target).is_some() && family <= target)
        })
}

#[test]
fn incremental_editor_candidates_exclude_newer_and_unknown_dependencies() {
    assert!(patch_component(Some("1.635"), &json!("1.615.0.1")));
    assert!(!patch_component(Some("1.615"), &json!("1.635.0.1")));
    assert!(!patch_component(Some("1.635"), &json!("0.620.0.1")));
    assert!(!patch_component(None, &Value::Null));
}
#[cfg(windows)]
fn language_settings() -> (Option<u32>, Option<u32>, Option<u32>) {
    let app = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey(r"Software\MITSUBISHI\SWnDN-GPPW2\App")
        .ok();
    let read = |key: &str| app.as_ref().and_then(|k| k.get_value::<u32, _>(key).ok());
    (read("CodePage"), read("ProjectCodePage"), read("LocaleID"))
}
#[cfg(not(windows))]
fn language_settings() -> (Option<u32>, Option<u32>, Option<u32>) {
    (None, None, None)
}
fn direct_language(ui: Option<u32>, project: Option<u32>, locale: Option<u32>) -> bool {
    (ui, project, locale) == (Some(936), Some(936), Some(2052))
}
#[test]
fn direct_compiler_rejects_unknown_or_foreign_language() {
    assert!(direct_language(Some(936), Some(936), Some(2052)));
    assert!(!direct_language(Some(932), Some(936), Some(2052)));
    assert!(!direct_language(Some(936), Some(950), Some(2052)));
    assert!(!direct_language(Some(936), Some(936), None));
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
    // Multi-language installations often carry all five resource DLLs.
    let (ui_page, project_page, locale) = language_settings();
    let chinese = direct_language(ui_page, project_page, locale);
    let profile = matched(&hashes).filter(|_| chinese);
    if let Some(profile) = profile {
        for (row, lib) in libraries.iter_mut().zip(profile.libs) {
            row["expectedSha256"] = json!(lib.sha256);
            row["status"] = json!("match");
        }
    }
    // The 936 resource is mandatory only for direct DLL calls. The editor
    // has independent per-language menu verification.
    let components = &libraries[..4];
    let observed = libraries[1]["fileVersion"].as_str();
    let family = observed.and_then(family_of).unwrap_or("unknown");
    let editor = root.join("GPPW2/GD2.exe");
    let editor_version = version(&editor);
    let editor_hash = fs::read(&editor)
        .ok()
        .filter(|bytes| architecture(bytes) == Some("x86"))
        .map(|raw| gxw_reader::project::sha(&raw));
    let consistent = observed.is_some()
        && editor_hash.is_some()
        && editor_version.as_deref().and_then(family_of) == Some(family)
        && components.iter().all(|v| v["architecture"] == "x86")
        && components
            .iter()
            .skip(1)
            .all(|v| v["fileVersion"].as_str().and_then(family_of) == Some(family));
    let registered = candidates().iter().any(|p| {
        p.canonicalize()
            .ok()
            .zip(root.canonicalize().ok())
            .is_some_and(|(a, b)| a == b)
    });
    let editor_family = editor_version.as_deref().and_then(family_of);
    let probe = editor_family.and_then(editor_profile);
    // Only the fixed editor self-test may run on incremental installations.
    // The direct compiler remains gated by the exact library hashes.
    let compatible_patch = editor_hash.is_some()
        && components.iter().all(|v| v["architecture"] == "x86")
        && components
            .iter()
            .skip(1)
            .all(|v| patch_component(editor_family, &v["fileVersion"]));
    let profile_dir_matches = super::profile_dir_matches();
    let ready = profile.is_some() && profile_dir_matches;
    let eligible = (consistent || compatible_patch) && registered && probe.is_some();
    #[cfg(windows)]
    let (menus, skipped) = if eligible {
        crate::editor::verified_menus(root)
    } else {
        (vec![], vec![])
    };
    #[cfg(not(windows))]
    let (menus, skipped): (Vec<String>, Vec<String>) = (vec![], vec![]);
    let resources: Vec<_> = menus
        .iter()
        .map(|code| {
            let hashes: Vec<_> = ["GD2", "GD2Ctrl", "GD2DataMng"]
                .iter()
                .map(|prefix| {
                    fs::read(root.join(format!("GPPW2/{prefix}_RC_{code}.dll")))
                        .ok()
                        .map(|bytes| gxw_reader::project::sha(&bytes))
                })
                .collect();
            json!([code, hashes])
        })
        .collect();
    let skipped_hashes: Vec<_> = skipped
        .iter()
        .map(|code| {
            let path = root.join(format!("GPPW2/GD2_RC_{code}.dll"));
            json!([
                code,
                fs::read(path)
                    .ok()
                    .map(|bytes| gxw_reader::project::sha(&bytes))
            ])
        })
        .collect();
    let fingerprints: Vec<_> = libraries.iter().map(|row| &row["actualSha256"]).collect();
    let fingerprint = gxw_reader::project::sha(
        json!([
            "editor-v4",
            ui_page,
            project_page,
            locale,
            editor_hash,
            editor_version,
            fingerprints,
            skipped_hashes,
            resources
        ])
        .to_string()
        .as_bytes(),
    );
    #[cfg(windows)]
    let editor_ready = eligible && !menus.is_empty() && crate::editor::verified(root, &fingerprint);
    #[cfg(not(windows))]
    let editor_ready = false;
    let mode = if ready {
        "verified_native"
    } else if editor_ready {
        "isolated_editor"
    } else if eligible {
        "editor_test_only"
    } else {
        "offline_only"
    };
    json!({"root":root,"verifiedProfile":profile.unwrap_or(reference).workspace_version,"detectedVersion":observed,
        "family":family,"matchedProfile":profile.map(|p|p.id),
        "uiCodePage":ui_page,"projectCodePage":project_page,"localeId":locale,"directLanguageMatched":chinese,"editorVersion":editor_version,"editorSha256":editor_hash,"registered":registered,"editorProfile":probe,
        "componentsConsistent":consistent,"editorFamily":editor_family,"incrementalEditorCandidate":!consistent && compatible_patch,"editorTestEligible":eligible,"mode":mode,
        "editorFingerprint":fingerprint,"verifiedMenuCodePages":menus,"menuVerified":!menus.is_empty(),
        "unverifiedMenuCodePages":skipped,"editorReady":editor_ready,"directDllReady":ready,"profileDirectoryMatches":profile_dir_matches,
        "capabilities":{"offlineRead":true,"offlinePreview":true,"ladderSourceCopy":true,"nativeCompile":ready || editor_ready,
            "editorLadder":editor_ready,"editorSfcEdit":editor_ready,
            "nativeSfcSave":ready||editor_ready,"editorRoundTripTest":eligible},"adapter":profile.map(|p|p.adapter),
        "verifiedCompiler":profile.map(|p|p.compiler_version),"maxSfcBlocks":profile.map(|p|p.max_blocks),
        "ready":ready,"libraries":libraries,"status":if ready{"matched"}else if profile.is_some(){"profile_directory_mismatch"}else{"unverified_components"}})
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
fn component(path: &Path) -> Value {
    match fs::read(path) {
        Ok(bytes) => json!({"status":"present","version":version(path),
            "architecture":architecture(&bytes),"sha256":gxw_reader::project::sha(&bytes)}),
        Err(error) => {
            json!({"status":if error.kind()==std::io::ErrorKind::NotFound {"missing"} else {"unreadable"}})
        }
    }
}

#[cfg(windows)]
fn mx_component(id: &str, view: u32) -> Value {
    use winreg::{
        enums::{HKEY_CLASSES_ROOT, KEY_READ},
        RegKey,
    };
    let root = RegKey::predef(HKEY_CLASSES_ROOT);
    let read = |key: String| {
        root.open_subkey_with_flags(key, KEY_READ | view)
            .and_then(|k| k.get_value::<String, _>(""))
            .ok()
    };
    let Some(clsid) = read(format!(r"{id}\CLSID")) else {
        return json!({"status":"unregistered"});
    };
    let Some(file) = read(format!(r"CLSID\{clsid}\InprocServer32")) else {
        return json!({"status":"missing_server"});
    };
    let path = Path::new(file.trim_matches('"'));
    if !matches!(path.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)))
        || !path.is_absolute()
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"))
    {
        return json!({"status":"unknown_location"});
    }
    component(path)
}

fn simulator_report(root: Option<&Path>) -> Value {
    let file = |relative: &str| {
        root.map(|root| component(&root.join("GPPW2/GX Simulator2").join(relative)))
    };
    let mut report = json!({"FXSimRun2":file("FXCPU/FXSimRun2.exe"),
        "SimManager":file("Common/SimManager.exe"),"tested":false});
    #[cfg(windows)]
    {
        use winreg::enums::{KEY_WOW64_32KEY, KEY_WOW64_64KEY};
        report["mx32"] = mx_component("ActProgType.ActProgType", KEY_WOW64_32KEY);
        report["mx64"] = mx_component("ActProgType64.ActProgType64", KEY_WOW64_64KEY);
    }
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
        let root = item["root"].as_str().map(PathBuf::from);
        item["simulator"] = simulator_report(root.as_deref());
        for key in ["root", "candidates", "error", "editorFingerprint"] {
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
    fn recognizes_localized_products_and_registered_subfolders() {
        assert!(product_name("MELSOFT GX Works2 1.635M"));
        assert!(product_name("gx works2 中文"));
        assert!(!product_name("GX Works20"));
        let dir = tempfile::tempdir().unwrap();
        for name in ["GPPW2", "DNaviZero", "Easysocket"] {
            fs::create_dir(dir.path().join(name)).unwrap();
        }
        assert_eq!(normalize(dir.path().join("GD2.exe")), dir.path());
        let exe = dir.path().join("GPPW2/GD2.exe");
        fs::write(&exe, b"fixture").unwrap();
        assert_eq!(normalize(exe), dir.path());
        assert_eq!(normalize(dir.path().join("GPPW2")), dir.path());
    }
    #[test]
    fn candidate_families_do_not_grant_native_access() {
        for family in [
            "1.570", "1.590", "1.607", "1.615", "1.625", "1.635", "1.636",
        ] {
            assert!(editor_profile(family).is_some());
            assert!(PROFILES
                .iter()
                .all(|p| !p.workspace_version.starts_with(family)));
        }
        for family in ["unknown", "1.62", "1.60x", "2.635"] {
            assert_eq!(editor_profile(family), None);
        }
        assert_eq!(family_of("1.635.0.2"), Some("1.635"));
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
        assert!(matched(&hashes[..4]).is_none());
        let mut foreign = hashes;
        foreign[4] = "different-resource";
        assert!(matched(&foreign).is_none());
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
