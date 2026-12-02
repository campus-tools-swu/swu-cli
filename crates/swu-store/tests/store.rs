use std::{
    fs,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use swu_core::*;
use swu_store::{DailyRateLimiter, LocalStore, account_hash};
use tempfile::TempDir;
fn setup() -> (TempDir, LocalStore) {
    let dir = TempDir::new().unwrap();
    let store = LocalStore::new(dir.path().join("private"));
    (dir, store)
}
fn cred(token: &str) -> OfCredential {
    OfCredential {
        token: token.into(),
        student_id: "123".into(),
        source: CredentialSource::ImportedToken,
    }
}
#[test]
fn vault_separates_profiles_and_services_and_replaces_existing_tokens() {
    let (_d, s) = setup();
    s.save_of("p", &cred("one")).unwrap();
    s.save_of("p", &cred("two")).unwrap();
    s.save_jw(
        "p",
        &JwCredential {
            cookies_json: "cookie".into(),
            student_id: None,
        },
    )
    .unwrap();
    assert_eq!(
        s.load_of("p").unwrap().unwrap().token.expose_secret(),
        "two"
    );
    assert_eq!(
        s.load_jw("p")
            .unwrap()
            .unwrap()
            .cookies_json
            .expose_secret(),
        "cookie"
    );
    assert!(s.load_of("q").unwrap().is_none());
    s.save_of("q", &cred("another")).unwrap();
    s.clear("p").unwrap();
    assert!(s.load_jw("p").unwrap().is_none());
    assert!(s.load_of("q").unwrap().is_some());
}
#[test]
fn run_lock_classifies_contention_and_releases_on_drop() {
    let (d, s) = setup();
    let g = s.try_acquire("a").unwrap();
    assert!(matches!(s.try_acquire("a"),Err(e) if e.category==ErrorCategory::LockBusy));
    assert!(s.try_acquire("b").is_ok());
    assert_eq!(
        fs::metadata(
            d.path()
                .join("private")
                .join(account_hash("a"))
                .join("run.lock")
        )
        .unwrap()
        .len(),
        0
    );
    drop(g);
    assert!(s.try_acquire("a").is_ok());
}

#[test]
fn quotas_hold_per_machine_and_per_user_and_reset() {
    let (d, _) = setup();
    let changed = Arc::new(AtomicBool::new(false));
    let clock = changed.clone();
    let lim = DailyRateLimiter::with_limits(d.path().join("private"), 2, 3, move || {
        if clock.load(Ordering::Acquire) {
            "2026-12-03".into()
        } else {
            "2026-12-02".into()
        }
    });
    let a = account_hash("a");
    let b = account_hash("b");
    for hash in [&a, &a, &b] {
        lim.check_and_record(hash).unwrap();
    }
    for hash in [&a, &b] {
        assert_eq!(
            lim.check_and_record(hash).unwrap_err().category,
            ErrorCategory::RateLimited
        );
    }
    changed.store(true, Ordering::Release);
    lim.check_and_record(&a).unwrap();
}
#[test]
fn status_and_coordinate_input_validation() {
    let (_d, s) = setup();
    assert!(s.load_day("p", "../escape").is_err());
    assert!(s.load_day("p", "2026-02-30").is_err());
    let entries: Vec<_> = (0..6)
        .map(|_| {
            let s = s.clone();
            std::thread::spawn(move || {
                s.append(
                    "person",
                    "2026-12-02",
                    AttemptEntry {
                        timestamp: 0,
                        status_code: AttemptStatus::Success,
                        stage: AttemptStage::Complete,
                        category: None,
                    },
                )
                .unwrap()
            })
        })
        .collect();
    for t in entries {
        t.join().unwrap();
    }
    assert_eq!(
        s.load_day("person", "2026-12-02").unwrap().attempts.len(),
        6
    );
    let r = CoordinateRecord {
        lat: 29.8,
        lon: 106.4,
        source: CoordinateSource::Official,
        timestamp: 2,
    };
    s.remember("a", &r).unwrap();
    s.remember("a", &CoordinateRecord { timestamp: 1, ..r })
        .unwrap();
    assert_eq!(s.latest("a").unwrap(), Some(r.clone()));
    assert!(
        s.remember("a", &CoordinateRecord { lat: f64::NAN, ..r })
            .is_err()
    );
}
#[cfg(windows)]
#[test]
fn dpapi_roundtrip_does_not_store_cleartext() {
    use swu_store::OsAccounts;
    let (d, s) = setup();
    let root = d.path().join("private");
    let os = OsAccounts::new(&root);
    let canary = "canary-synthetic-secret";
    os.save(
        "p",
        &AccountCredentials {
            username: "u".into(),
            password: canary.into(),
        },
    )
    .unwrap();
    s.save_of("p", &cred(canary)).unwrap();
    assert_eq!(
        os.load("p").unwrap().unwrap().password.expose_secret(),
        canary
    );
    for name in ["account.dpapi", "of.vault"] {
        let bytes = fs::read(root.join(account_hash("p")).join(name)).unwrap();
        assert!(!bytes.windows(canary.len()).any(|b| b == canary.as_bytes()));
    }
}
#[cfg(unix)]
#[test]
fn private_permissions_and_symlinks() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let (d, s) = setup();
    s.save_of("p", &cred("secret")).unwrap();
    let dir = d.path().join("private").join(account_hash("p"));
    let file = dir.join("of.vault");
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(s.load_of("p").is_err());
    assert!(s.save_of("p", &cred("oops")).is_err());
    fs::remove_file(&file).unwrap();
    let target = d.path().join("elsewhere");
    fs::write(&target, b"intact").unwrap();
    symlink(&target, &file).unwrap();
    symlink(&target, dir.join("run.lock")).unwrap();
    assert!(s.load_of("p").is_err());
    assert!(s.save_of("p", &cred("oops")).is_err());
    assert!(matches!(s.try_acquire("p"),Err(e) if e.category==ErrorCategory::LockError));
    assert_eq!(fs::read(&target).unwrap(), b"intact");
}

#[cfg(target_os = "linux")]
#[test]
fn headless_linux_credentials_roundtrip_and_reject_tampering() {
    use std::process::Command;
    use swu_store::OsAccounts;
    if std::env::var_os("SWU_TEST_HEADLESS_CHILD").is_none() {
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "headless_linux_credentials_roundtrip_and_reject_tampering",
            ])
            .env("SWU_TEST_HEADLESS_CHILD", "1")
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env_remove("SWU_VAULT_KEY")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let (d, _) = setup();
    let root = d.path().join("private");
    let os = OsAccounts::new(&root);
    let secret = "headless-synthetic-canary";
    os.save(
        "a",
        &AccountCredentials {
            username: "user".into(),
            password: secret.into(),
        },
    )
    .unwrap();
    assert_eq!(
        os.load("a").unwrap().unwrap().password.expose_secret(),
        secret
    );
    let path = root.join(account_hash("a")).join("account.enc");
    let mut bytes = fs::read(&path).unwrap();
    assert!(
        !bytes
            .windows(secret.len())
            .any(|window| window == secret.as_bytes())
    );
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(path, bytes).unwrap();
    assert!(os.load("a").is_err());
}

#[test]
fn second_process_observes_busy_runtime_lock() {
    const CHILD_ROOT: &str = "SWU_TEST_LOCK_CHILD_ROOT";
    if let Some(path) = std::env::var_os(CHILD_ROOT) {
        let s = LocalStore::new(path);
        assert!(matches!(s.try_acquire("profile"),Err(e) if e.category == ErrorCategory::LockBusy));
        return;
    }
    let (d, s) = setup();
    let _guard = s.try_acquire("profile").unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "second_process_observes_busy_runtime_lock"])
        .env(CHILD_ROOT, d.path().join("private"))
        .status()
        .unwrap();
    assert!(status.success());
}
