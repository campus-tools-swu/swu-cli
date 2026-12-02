use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Command,
};
use swu_core::{ErrorCategory, SwuError};
pub fn execute(args: &[OsString], root: &Path, account: &str, json: bool) -> Result<i32, SwuError> {
    let fail = || {
        SwuError::new(
            ErrorCategory::ConfigError,
            "plugin",
            "找不到插件或无法启动",
            false,
        )
    };
    let name = args
        .first()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        .ok_or_else(fail)?;
    let binary = format!("swu-{name}{}", env::consts::EXE_SUFFIX);
    let directories = std::iter::once(root.join("plugins")).chain(
        env::split_paths(&env::var_os("PATH").unwrap_or_default())
            .filter(|p| p.is_absolute())
            .collect::<Vec<PathBuf>>(),
    );
    let path = directories
        .map(|p| p.join(&binary))
        .find(|p| p.is_file())
        .ok_or_else(fail)?;
    let mut child = Command::new(path);
    child
        .args(&args[1..])
        .env_clear()
        .env("SWU_CLI_BIN", env::current_exe().map_err(|_| fail())?)
        .env("SWU_ACCOUNT", account)
        .env("SWU_JSON", if json { "1" } else { "0" })
        .env("SWU_CONFIG_DIR", root);
    let status = child.status().map_err(|_| fail())?;
    Ok(status.code().unwrap_or(1))
}
