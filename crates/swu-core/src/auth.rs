use crate::{SecretString, SwuError};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServiceDomain {
    Of,
    Jw,
}
#[derive(Clone)]
pub struct AccountCredentials {
    pub username: String,
    pub password: SecretString,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CredentialSource {
    IdmLogin,
    ImportedToken,
}
#[derive(Clone)]
pub struct OfCredential {
    pub token: SecretString,
    pub student_id: String,
    pub source: CredentialSource,
}
#[derive(Clone)]
pub struct JwCredential {
    pub cookies_json: SecretString,
    pub student_id: Option<String>,
}
pub enum CaptchaOutcome {
    Answer {
        code: String,
        confidence: Option<f32>,
    },
    LowConfidence {
        confidence: f32,
    },
    Cancelled,
}
pub trait CaptchaSolver: Send + Sync {
    fn solve(&self, image_bytes: &[u8]) -> Result<CaptchaOutcome, SwuError>;
    fn is_interactive(&self) -> bool {
        false
    }
}
pub trait AuthRateLimiter: Send + Sync {
    fn check_and_record(&self, username_hash: &str) -> Result<(), SwuError>;
}
#[async_trait]
pub trait OfAuthenticator: Send + Sync {
    async fn authenticate_of(&self, creds: &AccountCredentials) -> Result<SecretString, SwuError>;
}
#[async_trait]
pub trait JwAuthenticator: Send + Sync {
    async fn authenticate_jw(&self, creds: &AccountCredentials) -> Result<JwCredential, SwuError>;
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DormAddress {
    pub building: String,
    pub room: String,
}
#[async_trait]
pub trait DormAddressProvider: Send + Sync {
    async fn get_dorm_address(&self) -> Result<DormAddress, SwuError>;
}
