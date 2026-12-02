mod accounts;
mod files;
mod protect;
pub use accounts::{EnvironmentAccounts, OsAccounts};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};
use swu_core::*;
use zeroize::Zeroizing;

fn error(category: ErrorCategory, message: &'static str) -> SwuError {
    SwuError {
        category,
        stage: "store",
        safe_message: message,
        retryable: false,
    }
}
fn storage() -> SwuError {
    error(ErrorCategory::StorageError, "本地安全存储不可用")
}
pub fn account_hash(account: &str) -> String {
    hex::encode(Sha256::digest(account.as_bytes()))
}

#[derive(Clone)]
pub struct LocalStore {
    root: PathBuf,
}
impl LocalStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
    fn root(&self) -> Result<&Path, SwuError> {
        files::directory(&self.root)?;
        Ok(&self.root)
    }
    fn dir(&self, profile: &str) -> Result<PathBuf, SwuError> {
        let path = self.root()?.join(account_hash(profile));
        files::directory(&path)?;
        Ok(path)
    }
    fn status_path(&self, profile: &str, date: &str) -> Result<PathBuf, SwuError> {
        if !valid_date(date) {
            return Err(storage());
        }
        let path = self.dir(profile)?.join(date);
        files::directory(&path)?;
        Ok(path.join("status.json"))
    }
}
fn valid_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
        && s.parse::<jiff::civil::Date>().is_ok()
}

fn load<T: DeserializeOwned>(path: &Path, protected: bool) -> Result<Option<T>, SwuError> {
    let Some(bytes) = files::read(path)? else {
        return Ok(None);
    };
    let plain = if protected {
        protect::transform(&bytes, false)?
    } else {
        bytes
    };
    serde_json::from_slice(&plain)
        .map(Some)
        .map_err(|_| storage())
}
fn save<T: Serialize>(path: &Path, value: &T, protected: bool) -> Result<(), SwuError> {
    let plain = Zeroizing::new(serde_json::to_vec(value).map_err(|_| storage())?);
    let bytes = if protected {
        protect::transform(&plain, true)?
    } else {
        plain
    };
    files::write(path, &bytes)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OfData<S> {
    token: S,
    student_id: S,
    imported: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct JwData<S> {
    cookies_json: S,
    student_id: Option<S>,
}
impl TokenVault for LocalStore {
    fn load_of(&self, profile: &str) -> Result<Option<OfCredential>, SwuError> {
        let data: Option<OfData<String>> = load(&self.dir(profile)?.join("of.vault"), true)?;
        Ok(data.map(|d| OfCredential {
            token: SecretString::new(d.token),
            student_id: d.student_id,
            source: if d.imported {
                CredentialSource::ImportedToken
            } else {
                CredentialSource::IdmLogin
            },
        }))
    }
    fn save_of(&self, profile: &str, c: &OfCredential) -> Result<(), SwuError> {
        if c.token.expose_secret().is_empty() || c.student_id.is_empty() {
            return Err(storage());
        }
        save(
            &self.dir(profile)?.join("of.vault"),
            &OfData {
                token: c.token.expose_secret(),
                student_id: c.student_id.as_str(),
                imported: matches!(c.source, CredentialSource::ImportedToken),
            },
            true,
        )
    }
    fn load_jw(&self, profile: &str) -> Result<Option<JwCredential>, SwuError> {
        let data: Option<JwData<String>> = load(&self.dir(profile)?.join("jw.vault"), true)?;
        Ok(data.map(|d| JwCredential {
            cookies_json: SecretString::new(d.cookies_json),
            student_id: d.student_id,
        }))
    }
    fn save_jw(&self, profile: &str, c: &JwCredential) -> Result<(), SwuError> {
        if c.cookies_json.expose_secret().is_empty() {
            return Err(storage());
        }
        save(
            &self.dir(profile)?.join("jw.vault"),
            &JwData {
                cookies_json: c.cookies_json.expose_secret(),
                student_id: c.student_id.as_deref(),
            },
            true,
        )
    }
    fn clear(&self, profile: &str) -> Result<(), SwuError> {
        let path = self.dir(profile)?;
        files::remove(&path.join("of.vault"))?;
        files::remove(&path.join("jw.vault"))
    }
}

impl RuntimeLockFactory for LocalStore {
    fn try_acquire(&self, profile: &str) -> Result<Box<dyn RuntimeLockGuard>, SwuError> {
        Ok(Box::new(files::lock(
            &self.dir(profile)?.join("run.lock"),
            false,
        )?))
    }
}
impl StatusStore for LocalStore {
    fn load_day(&self, profile: &str, date: &str) -> Result<DailyStatusRecord, SwuError> {
        let data: Option<DailyStatusRecord> = load(&self.status_path(profile, date)?, false)?;
        match data {
            Some(r) if r.date == date => Ok(r),
            Some(_) => Err(storage()),
            None => Ok(DailyStatusRecord {
                date: date.to_owned(),
                attempts: vec![],
            }),
        }
    }
    fn append(&self, profile: &str, date: &str, attempt: AttemptEntry) -> Result<(), SwuError> {
        let path = self.status_path(profile, date)?;
        let _guard = files::lock(&path.with_extension("lock"), true)?;
        let mut record = self.load_day(profile, date)?;
        record.attempts.push(attempt);
        save(&path, &record, false)
    }
}

fn valid_coordinate(r: &CoordinateRecord) -> bool {
    r.timestamp >= 0 && (-90.0..=90.0).contains(&r.lat) && (-180.0..=180.0).contains(&r.lon)
}
impl CoordinateHistoryStore for LocalStore {
    fn latest(&self, building: &str) -> Result<Option<CoordinateRecord>, SwuError> {
        let r: Option<CoordinateRecord> =
            load(&self.dir(building)?.join("coordinate.json"), false)?;
        if r.as_ref().is_some_and(|r| !valid_coordinate(r)) {
            return Err(storage());
        }
        Ok(r)
    }
    fn remember(&self, building: &str, r: &CoordinateRecord) -> Result<(), SwuError> {
        if building.trim().is_empty() || !valid_coordinate(r) {
            return Err(storage());
        }
        let dir = self.dir(building)?;
        let _guard = files::lock(&dir.join("coordinate.lock"), true)?;
        if self
            .latest(building)?
            .is_none_or(|old| old.timestamp <= r.timestamp)
        {
            save(&dir.join("coordinate.json"), r, false)?;
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct Counts {
    date: String,
    accounts: BTreeMap<String, u32>,
}
pub struct DailyRateLimiter {
    store: LocalStore,
    account_limit: u32,
    machine_limit: u32,
    today: Arc<dyn Fn() -> String + Send + Sync>,
}
impl DailyRateLimiter {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self::with_limits(root, 3, 6, swu_core::today_shanghai)
    }
    pub fn with_limits(
        root: impl Into<PathBuf>,
        account_limit: u32,
        machine_limit: u32,
        today: impl Fn() -> String + Send + Sync + 'static,
    ) -> Self {
        Self {
            store: LocalStore::new(root),
            account_limit,
            machine_limit,
            today: Arc::new(today),
        }
    }
}
impl AuthRateLimiter for DailyRateLimiter {
    fn check_and_record(&self, hash: &str) -> Result<(), SwuError> {
        if hash.len() != 64 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(storage());
        }
        let dir = self.store.root()?;
        let _guard = files::lock(&dir.join("rate.lock"), true)?;
        let path = dir.join("rate.json");
        let today = (self.today)();
        if !valid_date(&today) {
            return Err(storage());
        }
        let mut counts: Counts = load(&path, false)?.unwrap_or_else(|| Counts {
            date: today.clone(),
            accounts: BTreeMap::new(),
        });
        if counts.date > today || !valid_date(&counts.date) {
            return Err(storage());
        }
        if counts.date < today {
            counts = Counts {
                date: today,
                accounts: BTreeMap::new(),
            };
        }
        let total: u64 = counts.accounts.values().map(|n| u64::from(*n)).sum();
        let n = counts
            .accounts
            .entry(hash.to_ascii_lowercase())
            .or_default();
        if *n >= self.account_limit || total >= u64::from(self.machine_limit) {
            return Err(error(
                ErrorCategory::RateLimited,
                "今日自动登录次数已达上限",
            ));
        }
        *n += 1;
        save(&path, &counts, false)
    }
}
