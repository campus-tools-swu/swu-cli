use crate::{AccountCredentials, ErrorCategory, JwCredential, OfCredential, SwuError};
use serde::{Deserialize, Serialize};

pub trait TokenVault: Send + Sync {
    fn load_of(&self, profile: &str) -> Result<Option<OfCredential>, SwuError>;
    fn save_of(&self, profile: &str, credential: &OfCredential) -> Result<(), SwuError>;
    fn load_jw(&self, profile: &str) -> Result<Option<JwCredential>, SwuError>;
    fn save_jw(&self, profile: &str, credential: &JwCredential) -> Result<(), SwuError>;
    fn clear(&self, profile: &str) -> Result<(), SwuError>;
}
pub trait AccountSecretStore: Send + Sync {
    fn load(&self, profile: &str) -> Result<Option<AccountCredentials>, SwuError>;
}
pub trait RuntimeLockGuard: Send {}
pub trait RuntimeLockFactory: Send + Sync {
    fn try_acquire(&self, profile: &str) -> Result<Box<dyn RuntimeLockGuard>, SwuError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoordinateSource {
    Official,
    Amap,
    Osm,
    History,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CoordinateRecord {
    pub lat: f64,
    pub lon: f64,
    pub source: CoordinateSource,
    pub timestamp: i64,
}
pub trait CoordinateHistoryStore: Send + Sync {
    fn latest(&self, building: &str) -> Result<Option<CoordinateRecord>, SwuError>;
    fn remember(&self, building: &str, record: &CoordinateRecord) -> Result<(), SwuError>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptStatus {
    Success,
    AlreadyCheckedIn,
    OnLeave,
    Failed,
    NoTask,
    Unconfirmed,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptStage {
    Auth,
    Profile,
    Leave,
    Transition,
    Location,
    Verify,
    Submit,
    Readback,
    Complete,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttemptEntry {
    pub timestamp: i64,
    pub status_code: AttemptStatus,
    pub stage: AttemptStage,
    pub category: Option<ErrorCategory>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DailyStatusRecord {
    pub date: String,
    pub attempts: Vec<AttemptEntry>,
}
pub trait StatusStore: Send + Sync {
    fn load_day(&self, profile: &str, date: &str) -> Result<DailyStatusRecord, SwuError>;
    fn append(&self, profile: &str, date: &str, attempt: AttemptEntry) -> Result<(), SwuError>;
}
