use serde_json::Value;
use std::{fs, path::Path, process::Output, time::Duration};
use swu_core::{
    AttemptEntry, AttemptStage, AttemptStatus, CredentialSource, ErrorCategory, JwCredential,
    OfCredential, StatusStore, TokenVault, today_shanghai,
};
use swu_store::LocalStore;
use tempfile::tempdir;

const CANARIES: [&str; 6] = [
    "PW_secret_fixture",
    "TOKEN_secret_fixture",
    "TICKET_secret_fixture",
    "COOKIE_secret_fixture",
    "CAPTCHA_secret_fixture",
    "STATE_secret_fixture",
];
fn safe(bytes: &[u8]) {
    let text = String::from_utf8_lossy(bytes);
    assert!(
        CANARIES.iter().all(|secret| !text.contains(secret)),
        "sensitive canary in output"
    );
}
fn envelope(out: &Output, ok: bool) -> Value {
    safe(&out.stdout);
    safe(&out.stderr);
    let data: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(data["ok"], ok);
    data
}
fn cli(dir: &Path) -> assert_cmd::Command {
    let mut cmd = super::swu();
    cmd.timeout(Duration::from_secs(10))
        .env("SWU_CONFIG_DIR", dir)
        .env("SWU_PASSWORD", CANARIES[0])
        .args(["--json", "--account", CANARIES[5]]);
    cmd
}
#[test]
fn cli_output_and_status_metadata_omit_secrets_on_success_and_error() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("store");
    let day = today_shanghai();
    let store = LocalStore::new(&root);
    store
        .save_of(
            CANARIES[5],
            &OfCredential {
                token: CANARIES[1].into(),
                student_id: "fixture".into(),
                source: CredentialSource::ImportedToken,
            },
        )
        .unwrap();
    store
        .save_jw(
            CANARIES[5],
            &JwCredential {
                cookies_json: serde_json::json!({"sid":CANARIES[3],"ticket":CANARIES[2]})
                    .to_string()
                    .into(),
                student_id: None,
            },
        )
        .unwrap();
    store
        .append(
            CANARIES[5],
            &day,
            AttemptEntry {
                timestamp: 1,
                status_code: AttemptStatus::Failed,
                stage: AttemptStage::Auth,
                category: Some(ErrorCategory::CaptchaFailed),
            },
        )
        .unwrap();
    for args in [["auth", "status"], ["checkin", "status"]] {
        let out = cli(&root).args(args).output().unwrap();
        assert!(out.status.success());
        envelope(&out, true);
    }
    let input = CANARIES.join(" ");
    let out = cli(&root)
        .args(["auth", "import-token", "--from-stdin"])
        .write_stdin(input)
        .output()
        .unwrap();
    assert!(!out.status.success());
    envelope(&out, false);
    let profile = root.join(swu_store::account_hash(CANARIES[5]));
    let status = profile.join(day).join("status.json");
    safe(&fs::read(status).unwrap());
    // The vault payload itself contains the stored credentials. Its filenames
    // and all status data are safe to inspect independently of the OS backend.
    for entry in fs::read_dir(&root)
        .unwrap()
        .chain(fs::read_dir(&profile).unwrap())
    {
        safe(entry.unwrap().file_name().to_string_lossy().as_bytes());
    }
}
#[cfg(unix)]
#[test]
fn cli_refuses_exposed_or_symlinked_vault() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let temp = tempdir().unwrap();
    let root = temp.path().join("config");
    let profile = CANARIES[5];
    let store = LocalStore::new(&root);
    store
        .save_of(
            profile,
            &OfCredential {
                token: CANARIES[1].into(),
                student_id: "fixture".into(),
                source: CredentialSource::ImportedToken,
            },
        )
        .unwrap();
    let file = root.join(swu_store::account_hash(profile)).join("of.vault");
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    let out = cli(&root).args(["auth", "status"]).output().unwrap();
    assert!(!out.status.success());
    envelope(&out, false);
    let copy = temp.path().join("untouched");
    fs::rename(&file, &copy).unwrap();
    let original = fs::read(&copy).unwrap();
    symlink(&copy, &file).unwrap();
    let out = cli(&root).args(["auth", "logout"]).output().unwrap();
    assert!(!out.status.success());
    envelope(&out, false);
    assert_eq!(fs::read(copy).unwrap(), original);
    assert!(file.is_symlink());
}

#[tokio::test]
async fn upstream_error_body_is_absent_from_cli_json_and_stderr() {
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};
    let server = MockServer::start().await;
    Mock::given(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_string(format!(
            "<html><p>内部错误 {}</p></html>",
            CANARIES.join(" ")
        )))
        .expect(1)
        .mount(&server)
        .await;
    let url = server.uri();
    let root = tempdir().unwrap();
    let output = tokio::task::spawn_blocking(move || {
        cli(&root.path().join("config"))
            .args(["--utility-base-url", &url, "dorm", "buildings"])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(!output.status.success());
    let response = envelope(&output, false);
    assert_eq!(response["error"]["category"], "SchemaInvalid");
}
