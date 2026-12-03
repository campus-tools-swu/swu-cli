mod models;
pub use models::*;
use reqwest::{Client, cookie::Jar, redirect::Policy};
use serde_json::Value;
use std::{collections::BTreeMap, future::Future, sync::Arc, time::Duration};
use swu_core::{
    AccountCredentials, ErrorCategory, JwAuthenticator, JwCredential, SwuError, TokenVault,
};
use url::Url;

pub const DEFAULT_BASE: &str = "https://jw.swu.edu.cn";
pub type Result<T> = std::result::Result<T, SwuError>;
fn schema_at(stage: &'static str) -> SwuError {
    SwuError::new(
        ErrorCategory::SchemaInvalid,
        stage,
        "教务响应格式异常",
        false,
    )
}
fn schema() -> SwuError {
    schema_at("jw.parse")
}
fn config() -> SwuError {
    SwuError::new(
        ErrorCategory::ConfigError,
        "jw.config",
        "教务查询参数无效",
        false,
    )
}
fn expired() -> SwuError {
    SwuError::new(
        ErrorCategory::SessionExpired,
        "jw.session",
        "教务会话已失效",
        false,
    )
}
fn network() -> SwuError {
    SwuError::new(
        ErrorCategory::NetworkError,
        "jw.request",
        "教务请求失败",
        true,
    )
}
type Form = Vec<(&'static str, String)>;
pub struct JwClient {
    http: Client,
    base: Url,
}
fn term_form(year: u16, term: u8, all: bool) -> Result<Form> {
    if !(1900..=9999).contains(&year) || term > 3 || (!all && term == 0) {
        return Err(config());
    }
    Ok(vec![
        ("xnm", year.to_string()),
        (
            "xqm",
            if term == 0 {
                String::new()
            } else {
                (term * term * 3).to_string()
            },
        ),
    ])
}
fn mask(values: &[u8], max: u8) -> Result<u32> {
    if values.is_empty() {
        return Err(config());
    }
    values.iter().try_fold(0u32, |bits, &n| {
        if (1..=max).contains(&n) {
            Ok(bits | 1 << (n - 1))
        } else {
            Err(config())
        }
    })
}
impl JwClient {
    pub fn new(credential: &JwCredential, timeout: Duration) -> Result<Self> {
        Self::with_base(credential, DEFAULT_BASE, timeout)
    }
    pub fn with_base(credential: &JwCredential, base: &str, timeout: Duration) -> Result<Self> {
        let base = Url::parse(base).map_err(|_| config())?;
        let local = matches!(base.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"));
        let official = base.scheme() == "https"
            && base.host_str() == Some("jw.swu.edu.cn")
            && base.port().is_none();
        if !(official || local && matches!(base.scheme(), "http" | "https"))
            || !base.username().is_empty()
            || base.password().is_some()
        {
            return Err(config());
        }
        let jar = Arc::new(Jar::default());
        let cookies: BTreeMap<String, String> =
            serde_json::from_str(credential.cookies_json.expose_secret()).map_err(|_| config())?;
        if cookies.is_empty() {
            return Err(expired());
        }
        for (name, value) in cookies {
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_\x60|~".contains(&c))
                || value.is_empty()
                || !value
                    .bytes()
                    .all(|c| c.is_ascii_graphic() && !b"\";,\\ ".contains(&c))
            {
                return Err(config());
            }
            jar.add_cookie_str(&format!("{name}={value}; Path=/"), &base);
        }
        let http = Client::builder()
            .user_agent(concat!("swu-cli/", env!("CARGO_PKG_VERSION")))
            .cookie_provider(jar)
            .redirect(Policy::none())
            .timeout(timeout)
            .build()
            .map_err(|_| config())?;
        Ok(Self { http, base })
    }
    async fn read_response(&self, res: reqwest::Response) -> Result<String> {
        if matches!(res.status().as_u16(), 401 | 403) {
            return Err(expired());
        }
        if res.status().is_redirection() {
            let destination = res
                .headers()
                .get("location")
                .and_then(|s| s.to_str().ok())
                .unwrap_or("");
            return Err(
                if destination.to_ascii_lowercase().contains("login")
                    || destination.contains("idm.swu.edu.cn")
                {
                    expired()
                } else {
                    SwuError::new(
                        ErrorCategory::SchemaInvalid,
                        "jw.redirect",
                        "教务返回意外重定向",
                        false,
                    )
                },
            );
        }
        if !res.status().is_success() {
            return Err(network());
        }
        let text = res.text().await.map_err(|_| network())?;
        if text.trim_start().starts_with('<')
            && (text.contains("<h5>用户登录</h5>") || text.contains("统一身份认证"))
        {
            return Err(expired());
        }
        Ok(text)
    }
    async fn get(&self, path: &str) -> Result<String> {
        let res = self
            .http
            .get(self.base.join(path).map_err(|_| config())?)
            .send()
            .await
            .map_err(|_| network())?;
        self.read_response(res).await
    }
    async fn post(&self, path: &str, form: &Form) -> Result<String> {
        let res = self
            .http
            .post(self.base.join(path).map_err(|_| config())?)
            .form(form)
            .send()
            .await
            .map_err(|_| network())?;
        self.read_response(res).await
    }
    async fn json(&self, path: &str, form: &Form) -> Result<Value> {
        serde_json::from_str(&self.post(path, form).await?).map_err(|_| schema_at("jw.parse.json"))
    }
    async fn grid(&self, path: &str, mut form: Form, time: &str) -> Result<Vec<Value>> {
        form.extend([
            ("_search", "false".into()),
            ("nd", swu_core::epoch_millis().to_string()),
            ("queryModel.showCount", "100".into()),
            ("queryModel.sortOrder", "asc".into()),
            (
                "queryModel.sortName",
                if time == "11" { "cdbh+" } else { "" }.into(),
            ),
            ("time", time.into()),
        ]);
        let mut result = Vec::new();
        for page in 1..=100 {
            form.push(("queryModel.currentPage", page.to_string()));
            let data = self.json(path, &form).await?;
            form.pop();
            let rows = data
                .get("items")
                .or_else(|| data.get("rows"))
                .and_then(Value::as_array)
                .ok_or_else(schema)?;
            let total = field(&data, &["totalPage"]);
            let done = if total.is_empty() {
                rows.len() < 100
            } else {
                let last = total.parse::<usize>().map_err(|_| schema())?;
                if last == 0 {
                    return Ok(result);
                }
                if last > 100 || (page < last && rows.is_empty()) {
                    return Err(schema());
                }
                page >= last
            };
            result.extend(rows.iter().cloned());
            if done {
                return Ok(result);
            }
        }
        Err(schema())
    }
    pub async fn profile(&self) -> Result<Profile> {
        let data = self
            .json(
                "/jwglxt/xsxxxggl/xsxxwh_cxCkDgxsxx.html?gnmkdm=N100801",
                &vec![],
            )
            .await?;
        let missing_json_identity = data.is_null()
            || data
                .as_object()
                .is_some_and(|map| !map.contains_key("xh") && !map.contains_key("xm"));
        if missing_json_identity {
            let html = self
                .get("/jwglxt/xsxxxggl/xsgrxxwh_cxXsgrxx.html?gnmkdm=N100801")
                .await?;
            return Profile::parse_html(&html);
        }
        Profile::parse(&data)
    }
    pub async fn calendar(&self) -> Result<Calendar> {
        let raw = self
            .post(
                "/jwglxt/xtgl/index_cxAreaFive.html?localeKey=zh_CN&gnmkdm=index",
                &vec![],
            )
            .await?;
        Calendar::parse(&raw, swu_core::now_shanghai().date())
    }
    pub async fn schedule(&self, year: u16, term: u8) -> Result<Schedule> {
        let data = self
            .json(
                "/jwglxt/kbcx/xskbcx_cxXsKb.html?gnmkdm=N2151",
                &term_form(year, term, false)?,
            )
            .await?;
        Ok(Schedule {
            courses: data["kbList"]
                .as_array()
                .ok_or_else(|| schema_at("jw.parse.kblist"))?
                .iter()
                .map(Course::parse)
                .collect::<Result<_>>()?,
        })
    }
    pub async fn grades(&self, year: u16, term: u8) -> Result<Grades> {
        let rows = self
            .grid(
                "/jwglxt/cjcx/cjcx_cxDgXscj.html?doType=query&gnmkdm=N305005",
                term_form(year, term, true)?,
                "0",
            )
            .await?;
        let courses = rows.iter().map(Grade::parse).collect::<Result<Vec<_>>>()?;
        Ok(Grades {
            weighted_gpa: CreditGroup::from_grades(courses.iter()).weighted_gpa,
            courses,
        })
    }
    pub async fn grade_details(
        &self,
        year: u16,
        term: u8,
        class_id: &str,
    ) -> Result<Vec<GradeDetail>> {
        if class_id.trim().is_empty() {
            return Err(config());
        }
        let mut form = term_form(year, term, true)?;
        form.push(("jxb_id", class_id.into()));
        let rows = self
            .grid(
                "/jwglxt/cjcx/cjcx_cxXsXmcjList.html?gnmkdm=N305007",
                form,
                "1",
            )
            .await?;
        Ok(rows
            .iter()
            .map(|r| GradeDetail {
                name: field(r, &["xmblmc"]),
                score: field(r, &["xmcj"]),
                percentage: field(r, &["xmbl"]),
            })
            .collect())
    }
    pub async fn exams(&self, year: u16, term: u8) -> Result<Vec<Exam>> {
        let mut form = term_form(year, term, true)?;
        if term == 3 {
            form[1].1 = "16".into();
        }
        form.extend(["ksmcdmb_id", "kch", "kc", "ksrq"].map(|k| (k, String::new())));
        let rows = self
            .grid(
                "/jwglxt/kwgl/kscx_cxXsksxxIndex.html?doType=query&gnmkdm=N358105",
                form,
                "0",
            )
            .await?;
        Ok(rows
            .iter()
            .map(|r| Exam {
                title: field(r, &["ksmc", "ksmcmc", "ksmcdmb_name"]),
                course: field(r, &["kcmc", "jxbmc"]),
                date: field(r, &["ksrq"]),
                time: field(r, &["kssj"]),
                location: field(r, &["cdmc", "jsmc", "cdxqmc"]),
                seat: field(r, &["zwh"]),
            })
            .collect())
    }
    pub async fn credits(&self, year: u16, term: u8) -> Result<Credits> {
        Ok(Credits::from_grades(
            &self.grades(year, term).await?.courses,
        ))
    }
    pub async fn buildings(&self, year: u16, term: u8, campus: &str) -> Result<Vec<Building>> {
        let mut form = term_form(year, term, false)?;
        form.extend([("xqh_id", campus.into()), ("gnmkdm", "N2155".into())]);
        let data = self
            .json("/jwglxt/cdjy/cdjy_cxXqjc.html?gnmkdm=N2155", &form)
            .await?;
        Ok(data["lhList"]
            .as_array()
            .ok_or_else(schema)?
            .iter()
            .map(|r| Building {
                id: field(r, &["JXLDM"]),
                name: field(r, &["JXLMC"]),
            })
            .collect())
    }
    #[allow(clippy::too_many_arguments)]
    pub async fn classrooms(
        &self,
        year: u16,
        term: u8,
        campus: &str,
        building: &str,
        weeks: &[u8],
        weekdays: &[u8],
        periods: &[u8],
    ) -> Result<Vec<Classroom>> {
        mask(weekdays, 7)?;
        let mut form = term_form(year, term, false)?;
        form.extend([
            ("xqh_id", campus.into()),
            ("lh", building.into()),
            ("zcd", mask(weeks, 19)?.to_string()),
            (
                "xqj",
                weekdays
                    .iter()
                    .map(u8::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
            ),
            ("jcd", mask(periods, 14)?.to_string()),
            ("jyfs", "0".into()),
        ]);
        form.extend(
            [
                "cdlb_id",
                "cdejlb_id",
                "qszws",
                "jszws",
                "cdmc",
                "cdjylx",
                "sfbhkc",
            ]
            .map(|k| (k, String::new())),
        );
        let rows = self
            .grid(
                "/jwglxt/cdjy/cdjy_cxKxcdlb.html?doType=query&gnmkdm=N2155",
                form,
                "11",
            )
            .await?;
        Ok(rows
            .iter()
            .map(|r| Classroom {
                id: field(r, &["cd_id"]),
                name: field(r, &["cdmc"]),
                building: field(r, &["lh"]),
                seats: field(r, &["zws"]),
                campus: field(r, &["xqmc"]),
            })
            .collect())
    }
}

/// Execute a read against the cached session. Refresh an expired cached session once.
pub async fn with_session<T, F, Fut>(
    profile: &str,
    credentials: &AccountCredentials,
    vault: &dyn TokenVault,
    auth: &dyn JwAuthenticator,
    timeout: Duration,
    read: F,
) -> Result<T>
where
    F: Fn(JwClient) -> Fut,
    Fut: Future<Output = Result<T>>,
{
    if let Some(cached) = vault.load_jw(profile)? {
        match read(JwClient::new(&cached, timeout)?).await {
            Err(e) if e.category == ErrorCategory::SessionExpired => {}
            result => return result,
        }
    }
    let credential = auth.authenticate_jw(credentials).await?;
    vault.save_jw(profile, &credential)?;
    read(JwClient::new(&credential, timeout)?).await
}

#[cfg(test)]
mod tests;
