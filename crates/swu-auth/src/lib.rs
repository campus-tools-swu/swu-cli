mod des;
mod protocol;

use async_trait::async_trait;
use protocol::*;
use reqwest::{
    Client, Response,
    cookie::{CookieStore, Jar},
    header::LOCATION,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};
use swu_core::{
    AccountCredentials, AuthRateLimiter, CaptchaOutcome, CaptchaSolver, ErrorCategory,
    JwAuthenticator, JwCredential, OfAuthenticator, SecretString, SwuError,
};
use url::Url;

type Result<T> = std::result::Result<T, SwuError>;
fn changed_at(stage: &'static str) -> SwuError {
    SwuError::new(
        ErrorCategory::OAuthFlowChanged,
        stage,
        "认证流程发生变化，请在学校网页完成登录",
        false,
    )
}
fn changed() -> SwuError {
    changed_at("auth.redirect")
}
fn page_changed_at(stage: &'static str) -> SwuError {
    SwuError::new(
        ErrorCategory::LoginPageChanged,
        stage,
        "登录表单未通过校验",
        false,
    )
}
fn page_changed() -> SwuError {
    page_changed_at("auth.form.parse")
}
fn network() -> SwuError {
    SwuError::new(
        ErrorCategory::NetworkError,
        "auth.request",
        "无法连接学校认证服务",
        true,
    )
}
fn captcha() -> SwuError {
    SwuError::new(
        ErrorCategory::CaptchaFailed,
        "auth.captcha",
        "需要人工输入本次验证码",
        false,
    )
}
fn rejected_at(stage: &'static str) -> SwuError {
    SwuError::new(
        ErrorCategory::CredentialRejected,
        stage,
        "学校未确认指定账号的身份",
        false,
    )
}
fn rejected() -> SwuError {
    rejected_at("auth.identity")
}
fn ticket_error() -> SwuError {
    SwuError::new(
        ErrorCategory::TicketFailed,
        "auth.callback",
        "学校未签发可用的回调，请在网页完成认证",
        false,
    )
}
fn exchange_error_at(stage: &'static str) -> SwuError {
    SwuError::new(
        ErrorCategory::TokenExchangeFailed,
        stage,
        "学校未签发办事大厅令牌",
        false,
    )
}

/// Validate an office token obtained by the account holder.
pub fn validate_imported_of_token(value: &str) -> Result<SecretString> {
    if value.is_empty() || value.len() > 16384 || !value.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(SwuError::new(
            ErrorCategory::ConfigError,
            "import",
            "令牌格式无效",
            false,
        ));
    }
    Ok(SecretString::new(value))
}
async fn bytes(mut response: Response, limit: usize) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| network())? {
        if buf.len() + chunk.len() > limit {
            return Err(changed());
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}
fn redirect(sites: &Sites, r: &Response) -> Result<Url> {
    if !matches!(r.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
        return Err(changed_at("auth.redirect.status"));
    }
    let raw = r
        .headers()
        .get(LOCATION)
        .and_then(|h| h.to_str().ok())
        .ok_or_else(|| changed_at("auth.redirect.location"))?;
    let resolved = sites.normalize(
        r.url()
            .join(raw)
            .map_err(|_| changed_at("auth.redirect.url"))?,
    )?;
    Ok(resolved)
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Office,
    Academic,
}

pub struct UnifiedAuthEngine {
    solver: Arc<dyn CaptchaSolver>,
    limiter: Arc<dyn AuthRateLimiter>,
    timeout: Duration,
    sites: Sites,
    preferred_identity: Option<String>,
}
impl UnifiedAuthEngine {
    pub fn new(
        solver: Arc<dyn CaptchaSolver>,
        limiter: Arc<dyn AuthRateLimiter>,
        timeout: Duration,
    ) -> Result<Self> {
        if !solver.is_interactive() || timeout.is_zero() {
            return Err(captcha());
        }
        Ok(Self {
            solver,
            limiter,
            timeout,
            sites: Sites::official()?,
            preferred_identity: None,
        })
    }
    /// Select this server-offered identity code or label when IDM requests a choice.
    pub fn with_preferred_identity(mut self, identity: String) -> Self {
        self.preferred_identity = Some(identity);
        self
    }
    fn session(&self) -> Result<Session<'_>> {
        let jar = Arc::new(Jar::default());
        let http = Client::builder()
            .user_agent(concat!("swu-cli/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .cookie_provider(jar.clone())
            .timeout(self.timeout)
            .build()
            .map_err(|_| network())?;
        Ok(Session {
            engine: self,
            http,
            jar,
        })
    }
    pub async fn authenticate_both(
        &self,
        creds: &AccountCredentials,
    ) -> Result<(SecretString, JwCredential)> {
        // A fresh jar per invocation binds both services to this account.
        let session = self.session()?;
        let office = session.office(creds).await?;
        let jw = session.academic(creds).await?;
        Ok((office, jw))
    }
}
#[async_trait]
impl OfAuthenticator for UnifiedAuthEngine {
    async fn authenticate_of(&self, creds: &AccountCredentials) -> Result<SecretString> {
        self.session()?.office(creds).await
    }
}
#[async_trait]
impl JwAuthenticator for UnifiedAuthEngine {
    async fn authenticate_jw(&self, creds: &AccountCredentials) -> Result<JwCredential> {
        self.session()?.academic(creds).await
    }
}

struct Session<'a> {
    engine: &'a UnifiedAuthEngine,
    http: Client,
    jar: Arc<Jar>,
}
impl Session<'_> {
    async fn get(&self, url: &Url) -> Result<Response> {
        self.http
            .get(url.clone())
            .send()
            .await
            .map_err(|_| network())
    }
    /// Discover OAuth state and bind the federated login service to this invocation.
    async fn start(&self, target: Target) -> Result<(Url, Option<String>, Option<Url>)> {
        let s = &self.engine.sites;
        let entry = match target {
            Target::Office => of_entry_url(s),
            Target::Academic => at(&s.jw, JW_ENTRY),
        };
        let next = redirect(s, &self.get(&entry).await?)?;
        let (cas, state) = if target == Target::Office {
            let (url, state) = of_authorize(s, next)?;
            let cas = redirect(s, &self.get(&url).await?)?;
            if s.matches(&cas, &s.of, OF_CALLBACK) {
                return Ok((cas, Some(state), None));
            }
            s.check(&cas, &s.cas, CAS_LOGIN)?;
            let q = params(&cas)?;
            if q.len() != 2
                || required(&q, "service")? != at(&s.cas, CAS_CALLBACK).as_str()
                || required(&q, "originalRequestUrl")? != url.as_str()
            {
                return Err(changed_at("auth.redirect.start_of_cas"));
            }
            (cas, Some(state))
        } else {
            s.check(&next, &s.cas, CAS_LOGIN)
                .map_err(|_| changed_at("auth.redirect.start_jw_cas"))?;
            let q = params(&next)?;
            if q.len() != 1 || required(&q, "service")? != entry.as_str() {
                return Err(changed_at("auth.redirect.start_jw_service"));
            }
            (next, None)
        };
        let response = self.get(&cas).await?;
        if response.status().is_redirection() {
            return Ok((redirect(s, &response)?, state, None));
        }
        if response.status().as_u16() != 200 {
            return Err(changed_at("auth.redirect.start_cas_status"));
        }
        let html = String::from_utf8(bytes(response, 2 << 20).await?)
            .map_err(|_| changed_at("auth.redirect.start_cas_utf8"))?;
        if ![
            "window.location.href = url + 'federalEnable=true';",
            "window.location.href = url + \"federalEnable=true\";",
        ]
        .iter()
        .any(|marker| html.matches(marker).count() == 1)
        {
            return Err(changed_at("auth.redirect.start_federal"));
        }
        let auth = authorize_url(s, cas);
        let dest = redirect(s, &self.get(&auth).await?)?;
        Ok((dest, state, Some(auth)))
    }
    async fn submit_password(
        &self,
        url: &Url,
        authorize: &Url,
        creds: &AccountCredentials,
    ) -> Result<Response> {
        let s = &self.engine.sites;
        s.check(url, &s.idm, LOGIN)?;
        let q = params(url)?;
        if q.len() != 3
            || required(&q, "realm")? != "/"
            || required(&q, "service")? != "initService"
        {
            return Err(changed());
        }
        exact_goto(s, required(&q, "goto")?, authorize)?;
        let page = self.get(url).await?;
        if page.status().is_redirection() {
            return Ok(page);
        }
        if page.status().as_u16() != 200 {
            return Err(page_changed_at("auth.form.get_status"));
        }
        let html = String::from_utf8(bytes(page, 2 << 20).await?)
            .map_err(|_| page_changed_at("auth.form.get_utf8"))?;
        let base_form = login_form(s, url, &html, authorize)?;
        self.engine
            .limiter
            .check_and_record(&hex::encode(Sha256::digest(creds.username.as_bytes())))?;
        let mut encrypted_fields = base_form.fields;
        encrypted_fields.insert(
            "IDToken1".into(),
            des::encode(&creds.username, &base_form.random),
        );
        encrypted_fields.insert(
            "IDToken2".into(),
            des::encode(creds.password.expose_secret(), &base_form.random),
        );
        encrypted_fields.insert("IDToken3".into(), String::new());
        for attempt in 0..3 {
            let image = self.get(&at(&s.idm, IMAGE)).await?;
            if image.status().as_u16() != 200
                || !image
                    .headers()
                    .get("content-type")
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|ct| ct.starts_with("image/"))
            {
                return Err(captcha());
            }
            let image = bytes(image, 1 << 20).await?;
            let CaptchaOutcome::Answer {
                code,
                confidence: None,
            } = self.engine.solver.solve(&image)?
            else {
                return Err(captcha());
            };
            if !(3..=12).contains(&code.len()) || !code.bytes().all(|c| c.is_ascii_alphanumeric()) {
                return Err(captcha());
            }
            let mut fields = encrypted_fields.clone();
            fields.insert("validateCode".into(), code);
            let posted = self
                .http
                .post(at(&s.idm, LOGIN))
                .form(&fields)
                .send()
                .await
                .map_err(|_| network())?;
            if matches!(posted.status().as_u16(), 307 | 308) {
                return Err(changed());
            }
            let mut current = posted;
            let mut current_url = at(&s.idm, LOGIN);
            let mut left_login = false;
            for _ in 0..3 {
                if !matches!(current.status().as_u16(), 301..=303) {
                    break;
                }
                let next_url = redirect(s, &current)?;
                if !s.matches(&next_url, &s.idm, LOGIN) {
                    left_login = true;
                    break;
                }
                current_url = next_url;
                current = self.get(&current_url).await?;
                if matches!(current.status().as_u16(), 307 | 308) {
                    return Err(changed());
                }
            }
            if left_login {
                return Ok(current);
            }
            if current.status().as_u16() == 200 {
                let html = String::from_utf8(bytes(current, 2 << 20).await?)
                    .map_err(|_| page_changed_at("auth.form.post_utf8"))?;
                if [
                    "密码错误",
                    "用户名或密码",
                    "账号或密码",
                    "用户名密码错误",
                    "账户已锁定",
                ]
                .iter()
                .any(|marker| html.contains(marker))
                {
                    return Err(rejected());
                }
                if has_identity_marker(&html) {
                    let metadata = select_identity(
                        s,
                        &current_url,
                        &html,
                        required(&fields, "goto")?,
                        self.engine.preferred_identity.as_deref(),
                    )?;
                    let selected = self
                        .http
                        .post(at(&s.idm, LOGIN))
                        .form(&metadata)
                        .send()
                        .await
                        .map_err(|_| network())?;
                    if !matches!(selected.status().as_u16(), 301..=303) {
                        return Err(page_changed_at("auth.form.identity_status"));
                    }
                    return Ok(selected);
                }
                if [
                    "验证码错误",
                    "验证码不正确",
                    "验证码输入不正确",
                    "validateCode",
                ]
                .iter()
                .any(|marker| html.contains(marker))
                {
                    if attempt < 2 {
                        if let Ok(refreshed) = login_form(s, &current_url, &html, authorize) {
                            encrypted_fields = refreshed.fields;
                            encrypted_fields.insert(
                                "IDToken1".into(),
                                des::encode(&creds.username, &refreshed.random),
                            );
                            encrypted_fields.insert(
                                "IDToken2".into(),
                                des::encode(creds.password.expose_secret(), &refreshed.random),
                            );
                            encrypted_fields.insert("IDToken3".into(), String::new());
                        }
                        eprintln!("验证码未通过，正在刷新验证码（第 {}/3 次）...", attempt + 2);
                        continue;
                    }
                    return Err(captcha());
                }
                return Err(page_changed_at("auth.form.post_body"));
            }
            return Err(page_changed_at("auth.form.post_status"));
        }
        Err(captcha())
    }
    async fn login(
        &self,
        target: Target,
        creds: &AccountCredentials,
    ) -> Result<(Url, Option<String>)> {
        if creds.username.trim().is_empty() || creds.password.expose_secret().is_empty() {
            return Err(rejected());
        }
        let s = &self.engine.sites;
        let (mut next, state, auth) = self.start(target).await?;
        let mut submitted = false;
        let mut callback_seen = false;
        for _ in 0..16 {
            if target == Target::Office && s.matches(&next, &s.of, RETURN) {
                if !callback_seen {
                    return Err(ticket_error());
                }
                let has_ticket = issued_ticket(s, &next).is_ok();
                if !has_ticket {
                    let q = params(&next)?;
                    if q.len() != 1
                        || !of_next_matches(s, required(&q, "next")?)
                        || !matches!(next.fragment(), None | Some("/casLogin?from=/appCenter"))
                    {
                        return Err(ticket_error());
                    }
                }
                let mut req_url = next.clone();
                req_url.set_fragment(None);
                let r = self.get(&req_url).await?;
                if matches!(r.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                    next = redirect(s, &r)?;
                    continue;
                }
                if has_ticket && r.status().is_success() {
                    return Ok((next, None));
                }
                return Err(ticket_error());
            }
            if target == Target::Office && extract_ticket_landing(s, &next).is_some() {
                if !callback_seen {
                    return Err(ticket_error());
                }
                let r = self.get(&next).await?;
                if matches!(r.status().as_u16(), 200 | 404) {
                    return Ok((next, None));
                }
                next = redirect(s, &r)?;
                continue;
            }
            if next.fragment().is_some() {
                return Err(changed_at("auth.redirect.fragment"));
            }
            let r = if s.matches(&next, &s.idm, LOGIN) {
                if submitted {
                    return Err(page_changed_at("auth.form.resubmit"));
                }
                submitted = true;
                self.submit_password(
                    &next,
                    auth.as_ref()
                        .ok_or_else(|| changed_at("auth.redirect.missing_auth"))?,
                    creds,
                )
                .await?
            } else if target == Target::Office
                && callback_seen
                && s.matches(&next, &s.of, CAS_LOGIN)
            {
                self.get(&next).await?
            } else if s.matches(&next, &s.cas, CAS_LOGIN) {
                let q = params(&next).map_err(|_| changed_at("auth.redirect.cas_params"))?;
                let svc_raw =
                    required(&q, "service").map_err(|_| changed_at("auth.redirect.cas_service"))?;
                let svc =
                    Url::parse(svc_raw).map_err(|_| changed_at("auth.redirect.cas_service"))?;
                match target {
                    Target::Office => s
                        .check(&svc, &s.cas, CAS_CALLBACK)
                        .map_err(|_| changed_at("auth.redirect.cas_service"))?,
                    Target::Academic => s
                        .check(&svc, &s.jw, JW_ENTRY)
                        .map_err(|_| changed_at("auth.redirect.cas_service"))?,
                }
                self.get(&next).await?
            } else if target == Target::Office && s.matches(&next, &s.cas, CAS_AUTH) {
                let (clean, _) = of_authorize(s, next.clone())
                    .map_err(|_| changed_at("auth.redirect.cas_auth"))?;
                self.get(&clean).await?
            } else if target == Target::Office && s.matches(&next, &s.cas, CAS_CALLBACK) {
                let r = self.get(&next).await?;
                // SWU's CAS OAuth2 callbackAuthorize returns HTTP 412 with a single ticket query
                // param; transform it into the federal callback code when no callback was seen yet.
                if r.status().as_u16() == 412 && !callback_seen {
                    let st = cas_callback_ticket(s, &next).ok_or_else(ticket_error)?;
                    let state_val = state
                        .as_deref()
                        .ok_or_else(|| changed_at("auth.redirect.missing_state"))?;
                    let transformed = transform_ticket(&st);
                    next = build_of_callback_url(s, &transformed, state_val);
                    continue;
                }
                r
            } else if target == Target::Office && s.matches(&next, &s.of, OF_CALLBACK) {
                let q = params(&next).map_err(|_| changed_at("auth.redirect.of_params"))?;
                let state_actual =
                    required(&q, "state").map_err(|_| changed_at("auth.redirect.of_state"))?;
                if q.len() != 2
                    || state_actual
                        != state
                            .as_deref()
                            .ok_or_else(|| changed_at("auth.redirect.missing_state"))?
                {
                    return Err(changed_at("auth.redirect.of_state"));
                }
                required(&q, "code").map_err(|_| changed_at("auth.redirect.of_code"))?;
                callback_seen = true;
                self.get(&next).await?
            } else if target == Target::Academic && s.matches(&next, &s.jw, JW_ENTRY) {
                let q = params(&next)?;
                if callback_seen && q.is_empty() {
                    self.get(&next).await?
                } else {
                    required(&q, "ticket").map_err(|_| changed_at("auth.redirect.jw_ticket"))?;
                    if q.len() != 1 {
                        return Err(changed_at("auth.redirect.jw_entry"));
                    }
                    callback_seen = true;
                    self.get(&next).await?
                }
            } else if target == Target::Academic
                && callback_seen
                && next.origin() == s.jw.origin()
                && (s.matches(&next, &s.jw, JW_HOME) || next.path().starts_with("/jwglxt/"))
            {
                self.get(&next).await?
            } else if s.matches(&next, &s.idm, AUTHORIZE) {
                exact_goto(
                    s,
                    next.as_str(),
                    auth.as_ref()
                        .ok_or_else(|| changed_at("auth.redirect.missing_auth"))?,
                )
                .map_err(|_| changed_at("auth.redirect.goto"))?;
                self.get(&next).await?
            } else {
                return Err(changed_at("auth.redirect.path"));
            };
            if matches!(r.status().as_u16(), 404 | 412) {
                return Err(ticket_error());
            }
            if target == Target::Academic && callback_seen && r.status().as_u16() == 200 {
                let html = String::from_utf8(bytes(r, 2 << 20).await?).ok();
                return Ok((next, html));
            }
            next = redirect(s, &r)?;
        }
        Err(changed_at("auth.redirect.limit"))
    }
    async fn office(&self, creds: &AccountCredentials) -> Result<SecretString> {
        let s = &self.engine.sites;
        let (dest, _) = self.login(Target::Office, creds).await?;
        let ticket = issued_ticket(s, &dest)?;
        let response = self
            .http
            .get(at(&s.of, EXCHANGE))
            .query(&[("token", ticket.as_str()), ("remember", "true")])
            .send()
            .await
            .map_err(|_| network())?;
        if response.status().as_u16() != 200 {
            return Err(exchange_error_at("auth.exchange.status"));
        }
        let v: Value = serde_json::from_slice(&bytes(response, 1 << 20).await?)
            .map_err(|_| exchange_error_at("auth.exchange.json"))?;
        let token = validate_imported_of_token(
            v["data"]
                .as_str()
                .ok_or_else(|| exchange_error_at("auth.exchange.data"))?,
        )
        .map_err(|_| exchange_error_at("auth.exchange.token"))?;
        let r = self
            .http
            .get(at(&s.of, "/gateway/fighter-middle/api/auth/user"))
            .query(&[("appType", "fighter-portal")])
            .header("fighter-auth-token", token.expose_secret())
            .send()
            .await
            .map_err(|_| network())?;
        if r.status().as_u16() != 200 {
            return Err(rejected());
        }
        let v: Value = serde_json::from_slice(&bytes(r, 1 << 20).await?).map_err(|_| rejected())?;
        if v.pointer("/data/subject/username").and_then(Value::as_str) != Some(&creds.username) {
            return Err(rejected());
        }
        Ok(token)
    }
    async fn academic(&self, creds: &AccountCredentials) -> Result<JwCredential> {
        let (_landing_url, landing_html) = self.login(Target::Academic, creds).await?;
        let url = at(&self.engine.sites.jw, JW_PROFILE);
        let response = self
            .http
            .post(url.clone())
            .query(&[("gnmkdm", "N100801")])
            .form(&Fields::new())
            .send()
            .await
            .map_err(|_| network())?;
        if response.status().as_u16() != 200 {
            return Err(rejected_at("auth.identity.jw_status"));
        }
        let v: Value = serde_json::from_slice(&bytes(response, 1 << 20).await?)
            .map_err(|_| rejected_at("auth.identity.jw_json"))?;
        let mut confirmed = false;
        match &v {
            Value::Object(map) => {
                let xh = match map.get("xh") {
                    Some(Value::String(s)) => {
                        let t = s.trim();
                        (!t.is_empty()).then(|| t.to_owned())
                    }
                    Some(Value::Number(n)) => Some(n.to_string()),
                    _ => None,
                };
                if let Some(actual) = xh {
                    if actual != creds.username {
                        return Err(rejected_at("auth.identity.jw_xh_mismatch"));
                    }
                    confirmed = true;
                }
            }
            Value::Null => {}
            _ => return Err(rejected_at("auth.identity.jw_json_type")),
        }
        if !confirmed {
            let html_res = self
                .http
                .get(at(&self.engine.sites.jw, JW_PROFILE_HTML))
                .query(&[("gnmkdm", "N100801")])
                .send()
                .await
                .map_err(|_| network())?;
            if html_res.status().as_u16() != 200 {
                return Err(rejected_at("auth.identity.jw_html_status"));
            }
            let html = String::from_utf8(bytes(html_res, 2 << 20).await?)
                .map_err(|_| rejected_at("auth.identity.jw_html_utf8"))?;
            if is_jw_login_html(&html) {
                return Err(rejected_at("auth.identity.jw_html_login"));
            }
            if is_jw_perm_error_html(&html) {
                return Err(rejected_at("auth.identity.jw_html_perm"));
            }
            if let Some(actual) = extract_jw_student_id(&html)? {
                if actual != creds.username {
                    return Err(rejected_at("auth.identity.jw_html_mismatch"));
                }
                confirmed = true;
            }
        }
        if !confirmed
            && let Some(html) = landing_html.as_deref()
            && !is_jw_login_html(html)
            && !is_jw_perm_error_html(html)
            && let Some(actual) = extract_jw_student_id(html)?
        {
            if actual != creds.username {
                return Err(rejected_at("auth.identity.jw_home_mismatch"));
            }
            confirmed = true;
        }
        if !confirmed {
            return Err(rejected_at("auth.identity.jw_xh_missing"));
        }
        let parse_cookie_pairs = |target: &Url| -> Result<Vec<(String, String)>> {
            let Some(raw) = self.jar.cookies(target) else {
                return Ok(Vec::new());
            };
            let mut out = Vec::new();
            for pair in raw
                .to_str()
                .map_err(|_| rejected_at("auth.identity.jw_cookie_utf8"))?
                .split(';')
            {
                let (k, v) = pair
                    .trim()
                    .split_once('=')
                    .ok_or_else(|| rejected_at("auth.identity.jw_cookie_parse"))?;
                if !matches!(k, "JSESSIONID" | "route") {
                    continue;
                }
                if v.is_empty() {
                    return Err(rejected_at("auth.identity.jw_cookie_empty"));
                }
                out.push((k.into(), v.into()));
            }
            Ok(out)
        };
        let root_pairs = parse_cookie_pairs(&self.engine.sites.jw)?;
        let app_pairs = parse_cookie_pairs(&url)?;
        if app_pairs.is_empty() {
            return Err(rejected_at("auth.identity.jw_cookie_missing"));
        }
        let mut fields = Fields::new();
        for (k, v) in &app_pairs {
            // Prefer cookies scoped specifically under /jwglxt over root-path cookies.
            let is_app_scoped = !root_pairs.iter().any(|(rk, rv)| rk == k && rv == v);
            if is_app_scoped || !fields.contains_key(k) {
                fields.insert(k.clone(), v.clone());
            }
        }
        if !fields.contains_key("JSESSIONID") {
            return Err(rejected_at("auth.identity.jw_cookie_jsessionid"));
        }
        Ok(JwCredential {
            cookies_json: SecretString::new(
                serde_json::to_string(&fields)
                    .map_err(|_| rejected_at("auth.identity.jw_cookie_json"))?,
            ),
            student_id: Some(creds.username.clone()),
        })
    }
}
#[cfg(test)]
mod tests;
