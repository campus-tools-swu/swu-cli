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
fn changed() -> SwuError {
    SwuError::new(
        ErrorCategory::OAuthFlowChanged,
        "auth.redirect",
        "认证流程发生变化，请在学校网页完成登录",
        false,
    )
}
fn page_changed() -> SwuError {
    SwuError::new(
        ErrorCategory::LoginPageChanged,
        "auth.form",
        "登录表单未通过校验",
        false,
    )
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
fn rejected() -> SwuError {
    SwuError::new(
        ErrorCategory::CredentialRejected,
        "auth.identity",
        "学校未确认指定账号的身份",
        false,
    )
}
fn ticket_error() -> SwuError {
    SwuError::new(
        ErrorCategory::TicketFailed,
        "auth.callback",
        "学校未签发可用的回调，请在网页完成认证",
        false,
    )
}
fn exchange_error() -> SwuError {
    SwuError::new(
        ErrorCategory::TokenExchangeFailed,
        "auth.exchange",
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
        return Err(changed());
    }
    let raw = r
        .headers()
        .get(LOCATION)
        .and_then(|h| h.to_str().ok())
        .ok_or_else(changed)?;
    let resolved = sites.normalize(r.url().join(raw).map_err(|_| changed())?)?;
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
                return Err(changed());
            }
            (cas, Some(state))
        } else {
            s.check(&next, &s.cas, CAS_LOGIN)?;
            let q = params(&next)?;
            if q.len() != 1 || required(&q, "service")? != entry.as_str() {
                return Err(changed());
            }
            (next, None)
        };
        let response = self.get(&cas).await?;
        if response.status().is_redirection() {
            return Ok((redirect(s, &response)?, state, None));
        }
        if response.status().as_u16() != 200 {
            return Err(changed());
        }
        let html = String::from_utf8(bytes(response, 2 << 20).await?).map_err(|_| changed())?;
        if ![
            "window.location.href = url + 'federalEnable=true';",
            "window.location.href = url + \"federalEnable=true\";",
        ]
        .iter()
        .any(|marker| html.matches(marker).count() == 1)
        {
            return Err(changed());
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
            return Err(page_changed());
        }
        let html = String::from_utf8(bytes(page, 2 << 20).await?).map_err(|_| page_changed())?;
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
            if posted.status().as_u16() == 200 {
                let html =
                    String::from_utf8(bytes(posted, 2 << 20).await?).map_err(|_| page_changed())?;
                if ["密码错误", "用户名或密码", "账号或密码", "账户已锁定"]
                    .iter()
                    .any(|marker| html.contains(marker))
                {
                    return Err(rejected());
                }
                if html.contains("验证码错误") || html.contains("验证码不正确") {
                    if attempt < 2 {
                        continue;
                    }
                    return Err(captcha());
                }
                let metadata = select_identity(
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
                    return Err(page_changed());
                }
                return Ok(selected);
            }
            return Ok(posted);
        }
        Err(captcha())
    }
    async fn login(&self, target: Target, creds: &AccountCredentials) -> Result<Url> {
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
                if issued_ticket(s, &next).is_ok() {
                    return Ok(next);
                }
                let q = params(&next)?;
                if q.len() != 1
                    || required(&q, "next")? != s.of.as_str()
                    || !matches!(next.fragment(), None | Some("/casLogin?from=/appCenter"))
                {
                    return Err(ticket_error());
                }
                let mut req_url = next.clone();
                req_url.set_fragment(None);
                let r = self.get(&req_url).await?;
                next = redirect(s, &r)?;
                continue;
            }
            if target == Target::Office && extract_ticket_landing(s, &next).is_some() {
                if !callback_seen {
                    return Err(ticket_error());
                }
                let r = self.get(&next).await?;
                if matches!(r.status().as_u16(), 200 | 404) {
                    return Ok(next);
                }
                next = redirect(s, &r)?;
                continue;
            }
            if next.fragment().is_some() {
                return Err(changed());
            }
            let r = if s.matches(&next, &s.idm, LOGIN) {
                if submitted {
                    return Err(page_changed());
                }
                submitted = true;
                self.submit_password(&next, auth.as_ref().ok_or_else(changed)?, creds)
                    .await?
            } else if s.matches(&next, &s.cas, CAS_LOGIN) {
                let q = params(&next)?;
                let service = match target {
                    Target::Office => at(&s.cas, CAS_CALLBACK),
                    Target::Academic => at(&s.jw, JW_ENTRY),
                };
                if required(&q, "service")? != service.as_str() {
                    return Err(changed());
                }
                self.get(&next).await?
            } else if target == Target::Office && s.matches(&next, &s.cas, CAS_CALLBACK) {
                let r = self.get(&next).await?;
                // SWU's CAS OAuth2 callbackAuthorize returns HTTP 412 with a single ticket query
                // param; transform it into the federal callback code when no callback was seen yet.
                if r.status().as_u16() == 412 && !callback_seen {
                    let st = cas_callback_ticket(s, &next).ok_or_else(ticket_error)?;
                    let state_val = state.as_deref().ok_or_else(changed)?;
                    let transformed = transform_ticket(&st);
                    next = build_of_callback_url(s, &transformed, state_val);
                    continue;
                }
                r
            } else if target == Target::Office && s.matches(&next, &s.of, OF_CALLBACK) {
                let q = params(&next)?;
                if q.len() != 2 || required(&q, "state")? != state.as_deref().ok_or_else(changed)? {
                    return Err(changed());
                }
                required(&q, "code")?;
                callback_seen = true;
                self.get(&next).await?
            } else if target == Target::Academic && s.matches(&next, &s.jw, JW_ENTRY) {
                let q = params(&next)?;
                required(&q, "ticket")?;
                if q.len() != 1 {
                    return Err(changed());
                }
                callback_seen = true;
                self.get(&next).await?
            } else if target == Target::Academic
                && callback_seen
                && s.matches(&next, &s.jw, JW_HOME)
            {
                return Ok(next);
            } else if s.matches(&next, &s.idm, AUTHORIZE) {
                exact_goto(s, next.as_str(), auth.as_ref().ok_or_else(changed)?)?;
                self.get(&next).await?
            } else {
                return Err(changed());
            };
            if matches!(r.status().as_u16(), 404 | 412) {
                return Err(ticket_error());
            }
            if target == Target::Academic && callback_seen && r.status().as_u16() == 200 {
                return Ok(next);
            }
            next = redirect(s, &r)?;
        }
        Err(changed())
    }
    async fn office(&self, creds: &AccountCredentials) -> Result<SecretString> {
        let s = &self.engine.sites;
        let dest = self.login(Target::Office, creds).await?;
        let ticket = issued_ticket(s, &dest)?;
        let response = self
            .http
            .get(at(&s.of, EXCHANGE))
            .query(&[("token", ticket.as_str()), ("remember", "true")])
            .send()
            .await
            .map_err(|_| network())?;
        if response.status().as_u16() != 200 {
            return Err(exchange_error());
        }
        let v: Value = serde_json::from_slice(&bytes(response, 1 << 20).await?)
            .map_err(|_| exchange_error())?;
        let token = validate_imported_of_token(v["data"].as_str().ok_or_else(exchange_error)?)
            .map_err(|_| exchange_error())?;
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
        self.login(Target::Academic, creds).await?;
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
            return Err(rejected());
        }
        let v: Value =
            serde_json::from_slice(&bytes(response, 1 << 20).await?).map_err(|_| rejected())?;
        if v["xh"].as_str() != Some(&creds.username) {
            return Err(rejected());
        }
        let cookie = self.jar.cookies(&url).ok_or_else(rejected)?;
        let mut fields = Fields::new();
        for pair in cookie.to_str().map_err(|_| rejected())?.split(';') {
            let (k, v) = pair.trim().split_once('=').ok_or_else(rejected)?;
            // Keep only application session and load-balancer affinity cookies.
            if !matches!(k, "JSESSIONID" | "route") {
                continue;
            }
            if v.is_empty() || fields.insert(k.into(), v.into()).is_some() {
                return Err(rejected());
            }
        }
        if !fields.contains_key("JSESSIONID") {
            return Err(rejected());
        }
        Ok(JwCredential {
            cookies_json: SecretString::new(
                serde_json::to_string(&fields).map_err(|_| rejected())?,
            ),
            student_id: Some(creds.username.clone()),
        })
    }
}
#[cfg(test)]
mod tests;
