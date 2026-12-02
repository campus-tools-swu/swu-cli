use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ErrorCategory {
    CredentialRejected,
    CaptchaFailed,
    CaptchaLowConfidence,
    RateLimited,
    NetworkError,
    LoginPageChanged,
    OAuthFlowChanged,
    TicketFailed,
    TokenExchangeFailed,
    SessionExpired,
    SchemaInvalid,
    LocationOutOfArea,
    CampusNetworkRequired,
    StorageError,
    LockBusy,
    LockError,
    ConfigError,
    Unknown,
}
#[derive(Debug, Clone, Serialize)]
pub struct SwuError {
    pub category: ErrorCategory,
    pub stage: &'static str,
    pub safe_message: &'static str,
    pub retryable: bool,
}
impl SwuError {
    pub const fn new(
        category: ErrorCategory,
        stage: &'static str,
        safe_message: &'static str,
        retryable: bool,
    ) -> Self {
        Self {
            category,
            stage,
            safe_message,
            retryable,
        }
    }
}
impl std::fmt::Display for SwuError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.safe_message)
    }
}
impl std::error::Error for SwuError {}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn category_json_is_stable() {
        let encoded = serde_json::to_value(ErrorCategory::RateLimited).unwrap();
        assert_eq!(encoded, "RateLimited");
        assert_eq!(
            serde_json::from_value::<ErrorCategory>(encoded).unwrap(),
            ErrorCategory::RateLimited
        );
    }
}
