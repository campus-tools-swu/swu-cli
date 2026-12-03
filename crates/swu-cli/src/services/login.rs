use super::{Context, Result, bad, jw, missing, prompt_line, prompt_secret};
use crate::args::{Jw, Target};
use serde_json::{Value, json};
use std::{
    io::{self, IsTerminal},
    sync::Arc,
};
use swu_auth::UnifiedAuthEngine;
use swu_core::*;
use swu_jw::JwClient;
use swu_store::{EnvironmentAccounts, OsAccounts};

struct NoopRateLimiter;
impl AuthRateLimiter for NoopRateLimiter {
    fn check_and_record(&self, _username_hash: &str) -> Result<()> {
        Ok(())
    }
}

fn interactive() -> bool {
    io::stdin().is_terminal() && io::stderr().is_terminal()
}
fn identity_error() -> SwuError {
    SwuError::new(
        ErrorCategory::CredentialRejected,
        "identity",
        "配置已绑定其他学号，请使用对应账号配置",
        false,
    )
}

impl Context<'_> {
    pub(super) fn auth_engine(&self) -> Result<UnifiedAuthEngine> {
        UnifiedAuthEngine::new(
            Arc::new(swu_ocr::PromptSolver),
            Arc::new(NoopRateLimiter),
            self.timeout,
        )
    }
    pub(super) fn cached_identity(&self) -> Result<Option<String>> {
        let mut ids = Vec::new();
        if let Some(c) = self.store.load_of(self.account)? {
            ids.push(c.student_id)
        }
        if let Some(id) = self.store.load_jw(self.account)?.and_then(|c| c.student_id) {
            ids.push(id)
        }
        if self.account.bytes().all(|b| b.is_ascii_digit()) {
            ids.push(self.account.to_owned())
        }
        if ids.windows(2).any(|w| w[0] != w[1]) {
            return Err(identity_error());
        }
        Ok(ids.pop())
    }
    pub(super) fn check_identity(&self, actual: &str) -> Result<()> {
        if self.cached_identity()?.is_some_and(|id| id != actual) {
            Err(identity_error())
        } else {
            Ok(())
        }
    }
    pub(super) fn credentials(&self, expected: Option<&str>) -> Result<AccountCredentials> {
        if !interactive() {
            return Err(bad("人工登录需要交互终端，请在终端运行 auth login"));
        }
        let stored = match EnvironmentAccounts.load(self.account)? {
            Some(c) => Some(c),
            None => OsAccounts::new(self.root).load(self.account)?,
        };
        let account = if let Some(credentials) = stored {
            credentials
        } else {
            let username = if let Some(id) = expected {
                id.to_owned()
            } else {
                prompt_line("学校统一认证账号（学号）：", "读取学校账号失败")?
            };
            let password = prompt_secret("学校统一认证密码（隐藏输入）：", "读取密码失败")?;
            AccountCredentials {
                username,
                password: password.into(),
            }
        };
        if account.username.trim().is_empty() || account.password.expose_secret().is_empty() {
            return Err(bad("学号和密码不能为空"));
        }
        if expected.is_some_and(|id| id != account.username) {
            return Err(identity_error());
        }
        Ok(account)
    }
    pub(super) async fn login(&self, target: Target) -> Result<Value> {
        if !interactive() {
            return Err(bad(
                "请在交互终端登录，或通过 auth import-token、auth import-jw 导入已有会话",
            ));
        }
        let existing = self.cached_identity()?;
        let creds = self.credentials(existing.as_deref())?;
        let engine = self.auth_engine()?;
        let (of, jw) = match target {
            Target::All => {
                let (of, jw) = engine.authenticate_both(&creds).await?;
                (Some(of), Some(jw))
            }
            Target::Of => (Some(engine.authenticate_of(&creds).await?), None),
            Target::Jw => (None, Some(engine.authenticate_jw(&creds).await?)),
        };
        let result = json!({"authenticated":true,"of":of.is_some(),"jw":jw.is_some()});
        if let Some(token) = of {
            self.store.save_of(
                self.account,
                &OfCredential {
                    token,
                    student_id: creds.username,
                    source: CredentialSource::IdmLogin,
                },
            )?;
        }
        if let Some(credential) = jw {
            self.store.save_jw(self.account, &credential)?;
        }
        Ok(result)
    }
    pub(super) async fn jw_read(&self, action: &Jw) -> Result<Value> {
        let cached = self.store.load_jw(self.account)?;
        if let Some(ref credential) = cached {
            let result = match JwClient::new(credential, self.timeout) {
                Ok(client) => jw(client, action).await,
                Err(error) => Err(error),
            };
            match result {
                Err(err) if err.category == ErrorCategory::SessionExpired && interactive() => {}
                result => return result,
            }
        } else if !interactive() {
            return Err(missing());
        }
        let id = self.cached_identity()?;
        let creds = self.credentials(id.as_deref())?;
        let credential = self.auth_engine()?.authenticate_jw(&creds).await?;
        let client = JwClient::new(&credential, self.timeout)?;
        self.store.save_jw(self.account, &credential)?;
        jw(client, action).await
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::{Checkin, Cmd, Position};
    use std::time::Duration;
    use swu_store::LocalStore;
    use tempfile::tempdir;

    #[tokio::test]
    async fn piped_login_and_fresh_doctor_never_fall_back_to_cached_credentials() {
        if interactive() {
            return;
        }
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("unused");
        let store = LocalStore::new(&root);
        let ctx = Context {
            root: &root,
            store: &store,
            account: "default",
            timeout: Duration::from_secs(1),
            utility_base: "",
        };
        assert_eq!(
            ctx.login(Target::All).await.unwrap_err().category,
            ErrorCategory::ConfigError
        );
        let doctor = Cmd::Checkin {
            action: Checkin::Doctor(Position {
                latitude: None,
                longitude: None,
            }),
        };
        assert_eq!(
            ctx.execute(&doctor).await.unwrap_err().category,
            ErrorCategory::ConfigError
        );
        assert!(!root.exists());
    }

    #[test]
    fn bound_profile_does_not_accept_another_accounts_import() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("store");
        let store = LocalStore::new(&root);
        let ctx = Context {
            root: &root,
            store: &store,
            account: "2026000000",
            timeout: Duration::from_secs(1),
            utility_base: "",
        };
        assert!(ctx.check_identity("2026000000").is_ok());
        assert_eq!(
            ctx.check_identity("2026000001").unwrap_err().category,
            ErrorCategory::CredentialRejected
        );
    }

    #[test]
    fn interactive_login_has_no_local_daily_quota() {
        let limiter = NoopRateLimiter;
        for _ in 0..10 {
            assert!(limiter.check_and_record("0").is_ok());
        }
    }
}
