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

#[test]
fn startup_retry_requires_a_new_editor_and_exact_abort() {
    assert!(retryable_abort(BRIDGE_ABORT, Some(Duration::from_secs(1))));
    assert!(!retryable_abort(BRIDGE_ABORT, None));
    assert!(!retryable_abort(
        BRIDGE_ABORT,
        Some(Duration::from_secs(10))
    ));
    assert!(!retryable_abort(
        "program_check_failed",
        Some(Duration::ZERO)
    ));
    assert!(!retryable_abort(
        &format!("{BRIDGE_ABORT}; cleanup failed"),
        Some(Duration::ZERO)
    ));
}
#[cfg(windows)]
#[test]
fn startup_abort_never_overrides_a_real_receipt() {
    use std::os::windows::process::ExitStatusExt;
    let status = std::process::ExitStatus::from_raw(0xc0000409);
    let stderr = b"fatal runtime error: Rust cannot catch foreign exceptions, aborting";
    assert_eq!(
        bridge_receipt(status, b"", stderr, Ok(())).unwrap_err(),
        BRIDGE_ABORT
    );
    assert_ne!(
        bridge_receipt(status, b"partial", stderr, Ok(())).unwrap_err(),
        BRIDGE_ABORT
    );
    assert_eq!(
        bridge_receipt(
            status,
            br#"{"ok":false,"error":"rejected"}"#,
            stderr,
            Ok(())
        )
        .unwrap()["error"],
        "rejected"
    );
}

#[test]
fn collision_retries_once_in_a_fresh_copy_and_preserves_rejections() {
    for nested in [true, false] {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("input.gxw"), b"source").unwrap();
        let mut calls = 0;
        let reply = guarded_project(d.path(), "output.gxw", |dir| {
            calls += 1;
            if calls == 1 {
                return Ok(if nested {
                    json!({"ok":false,"project":{"workspacePidCollision":true}})
                } else {
                    json!({"ok":false,"workspacePidCollision":true})
                });
            }
            assert_ne!(dir, d.path());
            assert_eq!(fs::read(dir.join("input.gxw")).unwrap(), b"source");
            fs::write(dir.join("output.gxw"), b"saved").unwrap();
            Ok(json!({"ok":true}))
        })
        .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(reply["workspaceRecovery"]["attempts"], 2);
        assert_eq!(fs::read(d.path().join("output.gxw")).unwrap(), b"saved");
    }
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("input.gxw"), b"source").unwrap();
    let mut calls = 0;
    let denied = json!({"ok":false,"error":"原生临时目录：os error 183"});
    let result = guarded_project(d.path(), "output.gxw", |_| {
        calls += 1;
        Ok(denied.clone())
    })
    .unwrap();
    assert_eq!(result, denied);
    assert_eq!(calls, 1);
    let collision = json!({"ok":false,"workspacePidCollision":true});
    let result = guarded_project(d.path(), "output.gxw", |_| {
        calls += 1;
        Ok(collision.clone())
    })
    .unwrap();
    assert_eq!(calls, 3);
    assert_eq!(result["ok"], false);
    assert!(!d.path().join("output.gxw").exists());
    fs::write(d.path().join("output.gxw"), b"partial").unwrap();
    assert!(guarded_project(d.path(), "output.gxw", |_| {
        calls += 1;
        Ok(collision.clone())
    })
    .is_err());
    assert_eq!(calls, 4);
    assert_eq!(fs::read(d.path().join("output.gxw")).unwrap(), b"partial");
}

#[test]
fn external_switch_retries_in_private_copy_but_cleanup_failure_stops() {
    let d = tempfile::tempdir().unwrap();
    let input = d.path().join("input.gxw");
    fs::write(&input, b"source").unwrap();
    let mut calls = 0;
    let external = json!({"ok":false,"project":{"workspaceExternalTransition":true}});
    let r = guarded_project(d.path(), "output.gxw", |dir| {
        calls += 1;
        if calls == 1 {
            return Ok(external.clone());
        }
        assert_ne!(dir, d.path());
        assert_eq!(fs::read(dir.join("input.gxw")).unwrap(), b"source");
        fs::write(dir.join("output.gxw"), b"ok").unwrap();
        Ok(json!({"ok":true,"externalGxWaitMs":423}))
    })
    .unwrap();
    assert_eq!(
        r["editorStartupRecovery"]["reason"],
        "external_gx_transition"
    );
    assert_eq!(calls, 2);
    let mut report = json!({});
    reopen_evidence(&mut report, &r);
    assert_eq!(report["reopenExternalGxWaitMs"], 423);
    assert_eq!(retries(&report), 1);
    assert_eq!(fs::read(&input).unwrap(), b"source");
    let mut fail = external;
    fail["cleanupError"] = "unowned".into();
    let r = guarded_project(d.path(), "opened-hdb.bin", |_| {
        calls += 1;
        Ok(fail.clone())
    })
    .unwrap();
    assert_eq!(r, fail);
    assert_eq!(calls, 3);
}

#[test]
fn missing_marker_waits_only_for_vendor_removal_and_never_deletes_a_replacement() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().join("DZTempData");
    let pid = 51779;
    let native = base.join(pid.to_string());
    fs::create_dir_all(&native).unwrap();
    let pending = native.clone();
    let finalizer = thread::spawn(move || {
        thread::sleep(Duration::from_millis(970));
        fs::remove_dir(pending).unwrap();
    });
    checked_cleanup(root.path(), pid, &base, &native, Duration::from_secs(3)).unwrap();
    finalizer.join().unwrap();
    fs::create_dir(&native).unwrap();
    let other = native.join("other.txt");
    fs::write(&other, b"external").unwrap();
    assert!(checked_cleanup(root.path(), pid, &base, &native, Duration::from_millis(50)).is_err());
    assert_eq!(fs::read(other).unwrap(), b"external");
}

#[test]
fn denied_removal_requires_observed_disappearance_and_preserves_existing_content() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("5381");
    fs::create_dir(&path).unwrap();
    let external = path.join("foreign.txt");
    fs::write(&external, b"do not touch").unwrap();
    let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    assert!(!removal_finished(&path, &denied, Duration::from_millis(30)));
    assert_eq!(fs::read(&external).unwrap(), b"do not touch");
    let pending = path.clone();
    let vendor = thread::spawn(move || {
        thread::sleep(Duration::from_millis(80));
        fs::remove_file(external).unwrap();
        fs::remove_dir(pending).unwrap();
    });
    assert!(removal_finished(&path, &denied, Duration::from_secs(2)));
    vendor.join().unwrap();
    let unrelated = std::io::Error::from(std::io::ErrorKind::InvalidData);
    assert!(!removal_finished(&path, &unrelated, Duration::ZERO));
}
