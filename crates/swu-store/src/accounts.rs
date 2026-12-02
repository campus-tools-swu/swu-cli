use super::{LocalStore, storage};
use std::path::PathBuf;
use swu_core::{AccountCredentials, AccountSecretStore, SecretString, SwuError};
use zeroize::Zeroizing;

pub struct EnvironmentAccounts;

impl AccountSecretStore for EnvironmentAccounts {
    fn load(&self, profile: &str) -> Result<Option<AccountCredentials>, SwuError> {
        for (user, pass) in [
            ("SWU_USERNAME", "SWU_PASSWORD"),
            ("SWUDK_USERNAME", "SWUDK_PASSWORD"),
        ] {
            match (std::env::var_os(user), std::env::var_os(pass)) {
                (None, None) => continue,
                (Some(u), Some(p)) => {
                    let username = u.into_string().map_err(|_| storage())?;
                    let password = p.into_string().map_err(|_| storage())?;
                    if username.trim().is_empty() || password.is_empty() {
                        return Err(storage());
                    }
                    if profile != "default" && profile != username {
                        return Ok(None);
                    }
                    return Ok(Some(AccountCredentials {
                        username,
                        password: SecretString::new(password),
                    }));
                }
                _ => return Err(storage()),
            }
        }
        Ok(None)
    }
}

pub struct OsAccounts {
    store: LocalStore,
}
impl OsAccounts {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            store: LocalStore::new(root),
        }
    }
    pub fn save(&self, profile: &str, credentials: &AccountCredentials) -> Result<(), SwuError> {
        if credentials.username.trim().is_empty() || credentials.password.expose_secret().is_empty()
        {
            return Err(storage());
        }
        let data = Zeroizing::new(
            serde_json::to_string(&(&credentials.username, credentials.password.expose_secret()))
                .map_err(|_| storage())?,
        );
        self.save_bytes(profile, &data)
    }
}
impl AccountSecretStore for OsAccounts {
    fn load(&self, profile: &str) -> Result<Option<AccountCredentials>, SwuError> {
        let Some(data) = self.load_bytes(profile)? else {
            return Ok(None);
        };
        let (username, password): (String, String) =
            serde_json::from_slice(&data).map_err(|_| storage())?;
        Ok(Some(AccountCredentials {
            username,
            password: SecretString::new(password),
        }))
    }
}

#[cfg(windows)]
impl OsAccounts {
    fn load_bytes(&self, profile: &str) -> Result<Option<Zeroizing<Vec<u8>>>, SwuError> {
        super::files::read(&self.store.dir(profile)?.join("account.dpapi"))?
            .map(|b| super::protect::transform(&b, false))
            .transpose()
    }
    fn save_bytes(&self, profile: &str, plain: &str) -> Result<(), SwuError> {
        super::files::write(
            &self.store.dir(profile)?.join("account.dpapi"),
            &super::protect::transform(plain.as_bytes(), true)?,
        )
    }
}

#[cfg(target_os = "macos")]
impl OsAccounts {
    fn entry(&self, profile: &str) -> Result<keyring::Entry, SwuError> {
        let identity = super::account_hash(&format!("{:?}:{}", self.store.root()?, profile));
        keyring::Entry::new("swu-cli", &identity).map_err(|_| storage())
    }
    fn load_bytes(&self, profile: &str) -> Result<Option<Zeroizing<Vec<u8>>>, SwuError> {
        match self.entry(profile)?.get_password() {
            Ok(value) => Ok(Some(Zeroizing::new(value.into_bytes()))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(storage()),
        }
    }
    fn save_bytes(&self, profile: &str, plain: &str) -> Result<(), SwuError> {
        self.entry(profile)?
            .set_password(plain)
            .map_err(|_| storage())
    }
}

#[cfg(target_os = "linux")]
#[path = "linux_accounts.rs"]
mod linux;
