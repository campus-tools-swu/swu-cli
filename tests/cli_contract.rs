use assert_cmd::Command;
use serde_json::Value;
use tempfile::tempdir;
fn swu() -> Command {
    Command::new(assert_cmd::cargo::cargo_bin!("swu"))
}
#[test]
fn probe_only_exits_before_opening_store() {
    let d = tempdir().unwrap();
    let path = d.path().join("never-created");
    let output = swu()
        .env("SWU_CONFIG_DIR", &path)
        .env("SWU_PROBE_ONLY", "1")
        .args(["--json", "checkin", "run", "--token", "SECRET_CANARY"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(!path.exists());
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["ok"], false);
    assert!(!String::from_utf8_lossy(&output.stdout).contains("SECRET_CANARY"));
    assert!(output.stderr.is_empty());
}
#[test]
fn local_commands() {
    let d = tempdir().unwrap();
    for args in [
        &["--json", "auth", "status"][..],
        &["--json", "checkin", "status"],
        &["--json", "ocr", "status"],
        &["--json", "schedule", "template", "systemd"],
    ] {
        let out = swu()
            .env("SWU_CONFIG_DIR", d.path().join("config"))
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {:?}", out.stderr);
        let data: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(data["ok"], true);
    }
}
#[test]
fn completion_and_help() {
    swu().args(["completions", "bash"]).assert().success();
    swu().args(["jw", "--help"]).assert().success();
}

mod e2e_sso_and_services;
mod external_plugin;
mod lock_contention;
mod security_redaction;
