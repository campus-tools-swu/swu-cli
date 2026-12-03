mod checkin;
mod geocoding;
mod models;

pub use checkin::{CheckinOutcome, CheckinService};
pub use geocoding::{
    BEIBEI_CAMPUS, CampusBounds, Geocoder, RONGCHANG_CAMPUS, build_dormitory_queries,
    wgs84_to_gcj02,
};
pub use models::{
    Coordinates, DormitoryInfo, LeaveRecord, StudentProfile, Transition, VerifyResult,
};

use async_trait::async_trait;
use reqwest::{Client, RequestBuilder, Url, header};
use serde_json::{Value, json};
use std::time::Duration;
use swu_core::{DormAddress, DormAddressProvider, ErrorCategory, SecretString, SwuError};

const PROFILE: &str = "/gateway/fighter-middle/api/auth/user";
const API: &str = "/gateway/fighter-baida/api/";
const BUSINESS_KEY: &str = "d7402bfaebf411f1b5760242ac130002";
const MAX_LEAVE_PAGES: usize = 20;
type Result<T> = std::result::Result<T, SwuError>;

fn error(
    category: ErrorCategory,
    stage: &'static str,
    safe_message: &'static str,
    retryable: bool,
) -> SwuError {
    SwuError {
        category,
        stage,
        safe_message,
        retryable,
    }
}
fn schema(stage: &'static str) -> SwuError {
    error(
        ErrorCategory::SchemaInvalid,
        stage,
        "办事大厅返回了无法确认的数据",
        false,
    )
}

pub struct OfClient {
    http: Client,
    base: Url,
    token: header::HeaderValue,
}
impl OfClient {
    pub fn new(token: SecretString, timeout: Duration) -> Result<Self> {
        Self::with_base_url(token, "https://of.swu.edu.cn", timeout)
    }
    pub fn with_base_url(token: SecretString, base: &str, timeout: Duration) -> Result<Self> {
        let config = || {
            error(
                ErrorCategory::ConfigError,
                "client",
                "办事大厅连接参数无效",
                false,
            )
        };
        let base = Url::parse(base).map_err(|_| config())?;
        let local = matches!(base.host_str(), Some("127.0.0.1" | "[::1]"));
        if !(base.scheme() == "https" || base.scheme() == "http" && local)
            || base.host_str().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
            || base.path() != "/"
            || timeout.is_zero()
            || token.expose_secret().trim().is_empty()
        {
            return Err(config());
        }
        let mut token =
            header::HeaderValue::from_str(token.expose_secret()).map_err(|_| config())?;
        token.set_sensitive(true);
        let http = Client::builder()
            .user_agent(concat!("swu-cli/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(timeout)
            .build()
            .map_err(|_| config())?;
        Ok(Self { http, base, token })
    }
    fn endpoint(&self, path: &str) -> Url {
        let mut url = self.base.clone();
        url.set_path(path);
        url
    }
    fn post(&self, path: &str) -> RequestBuilder {
        self.http.post(self.endpoint(&format!("{API}{path}")))
    }
    async fn request(&self, req: RequestBuilder, stage: &'static str) -> Result<Value> {
        let net = || {
            error(
                ErrorCategory::NetworkError,
                stage,
                "办事大厅请求未完成",
                true,
            )
        };
        let expired = || {
            error(
                ErrorCategory::SessionExpired,
                stage,
                "办事大厅会话已过期",
                false,
            )
        };
        let mut response = req
            .header("fighter-auth-token", self.token.clone())
            .send()
            .await
            .map_err(|_| net())?;
        let status = response.status();
        if matches!(status.as_u16(), 401 | 403) {
            return Err(expired());
        }
        if status.is_server_error() {
            return Err(net());
        }
        if !status.is_success() {
            return Err(schema(if stage == "leave" {
                "leave.status"
            } else {
                stage
            }));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| net())? {
            if bytes.len() + chunk.len() > 2 * 1024 * 1024 {
                return Err(schema(if stage == "leave" {
                    "leave.size"
                } else {
                    stage
                }));
            }
            bytes.extend_from_slice(&chunk);
        }
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| {
            schema(if stage == "leave" {
                "leave.json"
            } else {
                stage
            })
        })?;
        if let Some(code) = value.get("code").filter(|v| !v.is_null()) {
            let code = code
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| code.to_string())
                .trim()
                .to_ascii_lowercase();
            match code.as_str() {
                "401" | "403" => return Err(expired()),
                "0" | "200" | "20000" | "00000" | "success" | "ok" | "true" => {}
                _ => {
                    return Err(schema(if stage == "leave" {
                        "leave.code"
                    } else {
                        stage
                    }));
                }
            }
        }
        if value.get("success") == Some(&Value::Bool(false)) {
            return Err(schema(if stage == "leave" {
                "leave.success_false"
            } else {
                stage
            }));
        }
        Ok(value)
    }
    pub async fn profile(&self) -> Result<StudentProfile> {
        let req = self
            .http
            .get(self.endpoint(PROFILE))
            .query(&[("appType", "fighter-portal")]);
        let v = self.request(req, "profile").await?;
        Ok(StudentProfile {
            student_id: models::text_at(&v, "/data/subject/username", "profile")?.to_owned(),
        })
    }
    pub async fn dorm(&self) -> Result<DormitoryInfo> {
        let v = self
            .request(self.post("cqlc/getDormitory").json(&json!({})), "dorm")
            .await?;
        DormitoryInfo::parse(&v)
    }
    pub async fn transition(&self) -> Result<Option<Transition>> {
        let req = self
            .post("cqtj/getTransitionByToday")
            .form(&[("pageNum", "1"), ("pageSize", "1")]);
        let v = self.request(req, "transition").await?;
        match records(&v, "transition")? {
            [] => Ok(None),
            [one] => Transition::parse(one).map(Some),
            _ => Err(schema("transition")),
        }
    }
    pub async fn leaves(&self) -> Result<Vec<LeaveRecord>> {
        self.leave_pages(false).await
    }
    async fn leave_pages(&self, stop_on_active: bool) -> Result<Vec<LeaveRecord>> {
        let endpoint = self.endpoint(&format!("{API}xsqjxj/listSelfLeaveData"));
        let mut leaves = Vec::new();
        for page in 1..=MAX_LEAVE_PAGES {
            let req = self
                .http
                .get(endpoint.clone())
                .query(&[("pageNum", page), ("pageSize", 100)]);
            let v = self.request(req, "leave").await?;
            let page = records(&v, "leave.records")?;
            if page.is_empty() {
                return Ok(leaves);
            }
            if page.len() > 100 {
                return Err(schema("leave.page_size"));
            }
            for item in page {
                let record = LeaveRecord::parse(item)?;
                let active = record.active();
                leaves.push(record);
                if stop_on_active && active {
                    return Ok(leaves);
                }
            }
        }
        Err(schema("leave"))
    }
    async fn verify(&self, coords: Coordinates, address: &str) -> Result<VerifyResult> {
        let req = self
            .post("cqlc/verify")
            .query(&[("businessKey", BUSINESS_KEY)])
            .json(&json!({"mapData": coords.verify_map_data(address, swu_core::epoch_millis())}));
        let v = self.request(req, "verify").await?;
        let yes = v
            .pointer("/data/isArea")
            .and_then(Value::as_bool)
            .ok_or_else(|| schema("verify"))?;
        Ok(VerifyResult {
            is_area: yes,
            tip_sanitized_code: if yes { "in_area" } else { "outside_area" },
        })
    }
}
fn records<'a>(v: &'a Value, stage: &'static str) -> Result<&'a [Value]> {
    v.pointer("/data/records")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| schema(stage))
}

pub struct OfDormProvider<'a>(&'a OfClient);
impl<'a> OfDormProvider<'a> {
    pub fn new(client: &'a OfClient) -> Self {
        Self(client)
    }
}
#[async_trait]
impl DormAddressProvider for OfDormProvider<'_> {
    async fn get_dorm_address(&self) -> Result<DormAddress> {
        let d = self.0.dorm().await?;
        Ok(DormAddress {
            building: d.building,
            room: d.room,
        })
    }
}
