use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use swu_core::RuntimeLockFactory;
use tempfile::tempdir;

#[test]
#[ignore = "lock holder for the real CLI subprocess"]
fn hold_lock() {
    let root = PathBuf::from(env::var_os("SWU_CONFIG_DIR").unwrap());
    let store = swu_store::LocalStore::new(&root);
    let _guard = store.try_acquire("fixture").unwrap();
    fs::write(root.join("ready"), b"").unwrap();
    let deadline = Instant::now() + Duration::from_secs(25);
    while !root.join("release").exists() {
        assert!(Instant::now() < deadline, "fixture timed out");
        thread::sleep(Duration::from_millis(20));
    }
}
fn files(dir: &Path) -> Vec<PathBuf> {
    let mut found = vec![];
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files(&path))
        } else {
            found.push(path)
        }
    }
    found.sort();
    found
}
#[test]
fn busy_run_returns_before_reading_vault_and_writes_no_status() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("config");
    // LocalStore owns its config directory permissions on POSIX.
    let store = swu_store::LocalStore::new(&root);
    drop(store.try_acquire("fixture").unwrap());
    super::external_plugin::fixture_plugin(&root.join("plugins"), "lockfixture");
    let mut holder = Command::new(assert_cmd::cargo::cargo_bin!("swu"))
        .env("SWU_CONFIG_DIR", &root)
        .args([
            "--account",
            "fixture",
            "lockfixture",
            "--ignored",
            "--exact",
            "lock_contention::hold_lock",
            "--nocapture",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    while !root.join("ready").exists() {
        assert!(holder.try_wait().unwrap().is_none(), "holder exited early");
        assert!(Instant::now() < deadline, "holder did not acquire the lock");
        thread::sleep(Duration::from_millis(15));
    }
    let before = files(&root);
    let run = || {
        super::swu()
            .timeout(Duration::from_secs(8))
            .env("SWU_CONFIG_DIR", &root)
            .env_remove("SWU_PROBE_ONLY")
            .env_remove("SWUDK_PROBE_ONLY")
            .args([
                "--account",
                "fixture",
                "--json",
                "checkin",
                "run",
                "--latitude",
                "29.81",
                "--longitude",
                "106.42",
            ])
            .output()
            .unwrap()
    };
    let contender = run();
    let after = files(&root);
    fs::write(root.join("release"), b"").unwrap();
    assert!(holder.wait().unwrap().success());
    assert_eq!(contender.status.code(), Some(0));
    assert!(contender.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&contender.stderr).trim(),
        "已有查寝任务正在运行"
    );
    assert_eq!(before, after);
    assert!(!after.iter().any(|p| p.ends_with("status.json")));
    let unlocked = run();
    assert_ne!(unlocked.status.code(), Some(0));
    assert_ne!(unlocked.stdout, contender.stdout);
}
