use super::*;
#[test]
fn cleanup_does_not_follow_an_unowned_marker() {
    let temp = tempfile::tempdir().unwrap();
    let kept = temp.path().join("keep");
    fs::create_dir(&kept).unwrap();
    fs::write(
        temp.path().join("native-temp-path.txt"),
        kept.to_str().unwrap(),
    )
    .unwrap();
    assert!(cleanup_worker(temp.path(), std::process::id()).is_err());
    assert!(kept.is_dir());
}

#[test]
fn distinguishes_missing_owned_cache_from_missing_or_wrong_owner() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().join("DZTempData");
    let workspace = root.path().join("request");
    fs::create_dir(&workspace).unwrap();
    let pid = 51777;
    let actual = base.join(pid.to_string());
    cleanup_record(&workspace, pid, &base, &actual).unwrap();
    assert!(cleanup_record(&workspace, pid, &base, &root.path().join(pid.to_string())).is_err());
    fs::create_dir_all(&actual).unwrap();
    let marker = actual.join("gxworks2-mcp-owner.txt");
    assert!(cleanup_record(&workspace, pid, &base, &actual)
        .unwrap_err()
        .contains("归属"));
    fs::write(&marker, root.path().to_str().unwrap()).unwrap();
    assert!(cleanup_record(&workspace, pid, &base, &actual).is_err() && actual.is_dir());
    fs::write(&marker, format!("\u{feff}{}\r\n", workspace.display())).unwrap();
    let recorded = format!("\u{feff}{}\r\n", actual.display());
    cleanup_record(&workspace, pid, &base, Path::new(marker_value(&recorded))).unwrap();
    assert!(!actual.exists());
}

#[test]
fn missing_executable_is_contextual_and_primary_failure_survives_cleanup() {
    let tmp = tempfile::tempdir().unwrap();
    let absent = tmp.path().join("absent.exe");
    let error = checked_bridge(absent, "GXWORKS2_NATIVE_BRIDGE").unwrap_err();
    assert!(error.contains("absent.exe") && error.contains("GXWORKS2_NATIVE_BRIDGE"));
    let failed = serde_json::json!({"ok":false,"error":"compiler error","stage":"check"});
    let r = finish(Ok(failed), Err("cleanup error".into())).unwrap();
    assert_eq!(r["stage"], "check");
    assert_eq!(r["error"], "compiler error");
    assert_eq!(r["cleanupError"], "cleanup error");
    let error = finish(Err("process timeout".into()), Err("unowned".into())).unwrap_err();
    assert!(error.contains("process timeout") && error.contains("unowned"));
    let good = finish(
        Ok(serde_json::json!({"ok":true,"stage":"save","saveStatus":"saved"})),
        Err("keep unowned directory".into()),
    )
    .unwrap();
    assert_eq!(good["ok"], true);
    assert_eq!(good["saveStatus"], "saved");
    assert_eq!(good["cleanupError"], "keep unowned directory");
}

#[test]
fn vendor_removes_directory_shortly_after_owner_file() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().join("DZTempData");
    let pid = 51778;
    let native = base.join(pid.to_string());
    fs::create_dir_all(&native).unwrap();
    let pending = native.clone();
    let finalizer = thread::spawn(move || {
        thread::sleep(Duration::from_millis(75));
        fs::remove_dir(pending).unwrap()
    });
    cleanup_record(root.path(), pid, &base, &native).unwrap();
    finalizer.join().unwrap();
    assert!(!native.exists());
}

#[test]
fn local_profile_must_resolve_to_the_same_directory() {
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    assert!(same_profile_dir(root.path(), &root.path().join(".")));
    assert!(!same_profile_dir(other.path(), root.path()));
    assert!(!same_profile_dir(Path::new("."), root.path()));
    assert!(!same_profile_dir(&root.path().join("missing"), root.path()));
}

#[test]
fn native_lock_waits_for_contention_but_keeps_a_deadline() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("fixture.lock");
    let first = acquire_lock(&path, Duration::ZERO).unwrap();
    let err = acquire_lock(&path, Duration::from_millis(35)).unwrap_err();
    assert!(err.contains("等待超时"), "{err}");
    let release = thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        drop(first);
    });
    let second = acquire_lock(&path, Duration::from_secs(3)).unwrap();
    release.join().unwrap();
    drop(second);
}

#[cfg(windows)]
#[test]
fn early_bridge_rejection_survives_stdin_failure() {
    use std::os::windows::process::ExitStatusExt;
    let status = std::process::ExitStatus::from_raw(7);
    let broken = || Err("broken pipe".to_string());
    let reply = bridge_receipt(
        status,
        br#"{"ok":false,"error":"bad profile","stage":"startup"}"#,
        b"",
        broken(),
    )
    .unwrap();
    assert_eq!(reply["error"], "bad profile");
    assert_eq!(reply["stage"], "startup");
    let failure = bridge_receipt(status, b"", b"library missing", broken()).unwrap_err();
    assert!(
        failure.contains("library missing")
            && failure.contains("broken pipe")
            && failure.contains('7'),
        "{failure}"
    );
    assert!(bridge_receipt(
        std::process::ExitStatus::from_raw(0),
        br#"{"ok":true}"#,
        b"",
        broken()
    )
    .is_err());
}
