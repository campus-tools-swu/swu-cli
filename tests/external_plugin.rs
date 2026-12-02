use std::{
    env, fs,
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::tempdir;

pub(super) fn fixture_plugin(dir: &Path, name: &str) {
    fs::create_dir_all(dir).unwrap();
    let target = dir.join(format!("swu-{name}{}", env::consts::EXE_SUFFIX));
    // The test harness is a native executable on every supported host. Its
    // --exact switch selects a single helper without requiring a shell or rustc.
    let executable = env::current_exe().unwrap();
    if fs::hard_link(&executable, &target).is_err() {
        fs::copy(executable, target).unwrap();
    }
}

#[test]
#[ignore = "selected by name in a subprocess"]
fn inspect_environment() {
    let args: Vec<_> = env::args().collect();
    assert!(
        args.windows(2)
            .any(|w| w == ["--skip", "argument with spaces"])
    );
    assert_eq!(env::var("SWU_ACCOUNT").unwrap(), "fixture-account");
    assert_eq!(env::var("SWU_JSON").unwrap(), "1");
    let root = PathBuf::from(env::var_os("SWU_CONFIG_DIR").unwrap());
    assert!(root.is_absolute());
    assert!(PathBuf::from(env::var_os("SWU_CLI_BIN").unwrap()).is_file());
    for key in [
        "SWU_PASSWORD",
        "SWUDK_PASSWORD",
        "SWU_TOKEN",
        "SWU_COOKIE",
        "UNRELATED_SECRET",
    ] {
        assert!(env::var_os(key).is_none(), "{key} was inherited");
    }
    println!("plugin fixture received arguments");
    std::process::exit(37);
}

#[test]
fn plugin_lookup_forwards_argv_and_exit_code_with_isolated_environment() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("config");
    let path = dir.path().join("path");
    let local = root.join("plugins");
    fixture_plugin(&local, "inspect");
    fixture_plugin(&path, "inspect");
    // Invalid executable shadows the good local copy if the search order regresses.
    let path_binary = path.join(format!("swu-inspect{}", env::consts::EXE_SUFFIX));
    fs::remove_file(&path_binary).unwrap();
    fs::write(&path_binary, b"invalid executable").unwrap();
    let invoke = || {
        let mut cmd = super::swu();
        cmd.timeout(Duration::from_secs(15))
            .env("PATH", &path)
            .env("SWU_CONFIG_DIR", &root)
            .env("SWU_PASSWORD", "pass-fixture")
            .env("SWUDK_PASSWORD", "legacy-fixture")
            .env("SWU_TOKEN", "token-fixture")
            .env("SWU_COOKIE", "cookie-fixture")
            .env("UNRELATED_SECRET", "arbitrary-fixture")
            .args([
                "--account",
                "fixture-account",
                "--json",
                "inspect",
                "--ignored",
                "--exact",
                "external_plugin::inspect_environment",
                "--skip",
                "argument with spaces",
                "--nocapture",
            ]);
        cmd.output().unwrap()
    };
    let verify = |out: std::process::Output| {
        assert_eq!(out.status.code(), Some(37), "{:?}", out.stderr);
        assert!(String::from_utf8_lossy(&out.stdout).contains("plugin fixture received arguments"));
    };
    verify(invoke());
    fs::remove_file(local.join(format!("swu-inspect{}", env::consts::EXE_SUFFIX))).unwrap();
    fs::remove_file(path_binary).unwrap();
    fixture_plugin(&path, "inspect");
    verify(invoke());
}
