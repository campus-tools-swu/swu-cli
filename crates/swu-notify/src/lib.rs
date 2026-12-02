use async_trait::async_trait;
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor, message::Mailbox,
    transport::smtp::authentication::Credentials,
};
use reqwest::{
    Client,
    header::{HeaderMap, HeaderName, HeaderValue},
    redirect::Policy,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};
use swu_core::{AttemptStatus, DailyStatusRecord, ErrorCategory, Notifier, SecretString, SwuError};
use url::Url;

const TIMEOUT: Duration = Duration::from_secs(10);
fn config() -> SwuError {
    SwuError::new(ErrorCategory::ConfigError, "notify", "通知配置无效", false)
}
fn failure() -> SwuError {
    SwuError::new(ErrorCategory::NetworkError, "notify", "通知发送失败", false)
}
fn client() -> Result<Client, SwuError> {
    Client::builder()
        .redirect(Policy::none())
        .timeout(TIMEOUT)
        .build()
        .map_err(|_| config())
}

pub fn daily_summary(d: &DailyStatusRecord) -> String {
    let latest = d.attempts.iter().max_by_key(|a| a.timestamp);
    let label = match latest.map(|a| a.status_code) {
        None => "今日暂无查寝记录",
        Some(AttemptStatus::Success) => "今日查寝已确认成功",
        Some(AttemptStatus::AlreadyCheckedIn) => "今日已完成查寝",
        Some(AttemptStatus::OnLeave) => "今日请假中",
        Some(AttemptStatus::Failed) => "今日查寝失败",
        Some(AttemptStatus::NoTask) => "今日暂无查寝任务",
        Some(AttemptStatus::Unconfirmed) => "今日查寝结果待确认",
    };
    format!("{}（共 {} 次记录）", label, d.attempts.len())
}

fn endpoint(s: &str) -> Result<Url, SwuError> {
    let url = Url::parse(s).map_err(|_| config())?;
    let loopback = match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    if !(url.scheme() == "https" || (url.scheme() == "http" && loopback))
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(config());
    }
    Ok(url)
}
pub struct TelegramNotifier {
    client: Client,
    url: Url,
    chat: SecretString,
}
impl TelegramNotifier {
    pub fn new(base: &str, token: SecretString, chat: SecretString) -> Result<Self, SwuError> {
        let mut url = endpoint(base)?;
        let token = token.expose_secret();
        if token.is_empty()
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b":_-".contains(&b))
            || chat.expose_secret().trim().is_empty()
        {
            return Err(config());
        }
        url.path_segments_mut()
            .map_err(|_| config())?
            .pop_if_empty()
            .push(&format!("bot{token}"))
            .push("sendMessage");
        Ok(Self {
            client: client()?,
            url,
            chat,
        })
    }
}
#[async_trait]
impl Notifier for TelegramNotifier {
    fn name(&self) -> &'static str {
        "telegram"
    }
    async fn send(&self, title: &str, body: &str) -> Result<(), SwuError> {
        let response = self
            .client
            .post(self.url.clone())
            .json(&json!({"chat_id":self.chat.expose_secret(),"text":format!("{title}\n{body}")}))
            .send()
            .await
            .map_err(|_| failure())?;
        if !response.status().is_success() {
            return Err(failure());
        }
        let result: Value = response.json().await.map_err(|_| failure())?;
        if result.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(failure());
        }
        Ok(())
    }
}

pub struct WebhookNotifier {
    client: Client,
    url: Url,
    headers: HeaderMap,
    template: Value,
}
impl WebhookNotifier {
    pub fn new(
        url: &str,
        headers: BTreeMap<String, String>,
        template: Option<Value>,
    ) -> Result<Self, SwuError> {
        let mut fields = HeaderMap::new();
        for (key, value) in headers {
            let name = HeaderName::from_bytes(key.as_bytes()).map_err(|_| config())?;
            if matches!(
                name.as_str(),
                "host" | "content-length" | "transfer-encoding" | "connection"
            ) {
                return Err(config());
            }
            let mut header = HeaderValue::from_str(&value).map_err(|_| config())?;
            header.set_sensitive(true);
            fields.insert(name, header);
        }
        let template = template.unwrap_or_else(|| json!({"title":"{title}","body":"{body}"}));
        if !template.is_object() {
            return Err(config());
        }
        Ok(Self {
            client: client()?,
            url: endpoint(url)?,
            headers: fields,
            template,
        })
    }
}

fn render(value: &mut Value, title: &str, body: &str) {
    match value {
        Value::String(s) => {
            // Split the configured template before substitution so payload text stays literal.
            *s = s
                .split("{title}")
                .map(|part| part.replace("{body}", body))
                .collect::<Vec<_>>()
                .join(title);
        }
        Value::Array(a) => a.iter_mut().for_each(|v| render(v, title, body)),
        Value::Object(o) => o.values_mut().for_each(|v| render(v, title, body)),
        _ => {}
    }
}
#[async_trait]
impl Notifier for WebhookNotifier {
    fn name(&self) -> &'static str {
        "webhook"
    }
    async fn send(&self, title: &str, body: &str) -> Result<(), SwuError> {
        let mut message = self.template.clone();
        render(&mut message, title, body);
        let response = self
            .client
            .post(self.url.clone())
            .headers(self.headers.clone())
            .json(&message)
            .send()
            .await
            .map_err(|_| failure())?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(failure())
        }
    }
}

pub struct SmtpNotifier {
    smtp: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
    to: Mailbox,
}
fn mailbox(s: &str) -> Result<Mailbox, SwuError> {
    if s.chars().any(char::is_control) {
        return Err(config());
    }
    s.parse().map_err(|_| config())
}
impl SmtpNotifier {
    pub fn new(
        host: &str,
        port: u16,
        from: &str,
        to: &str,
        credentials: Option<(String, SecretString)>,
    ) -> Result<Self, SwuError> {
        let from = mailbox(from)?;
        let to = mailbox(to)?;
        if host.is_empty() || host.chars().any(char::is_whitespace) {
            return Err(config());
        }
        let builder = match port {
            465 => AsyncSmtpTransport::<Tokio1Executor>::relay(host),
            587 => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(host),
            _ => return Err(config()),
        }
        .map_err(|_| config())?
        .port(port)
        .timeout(Some(TIMEOUT));
        let builder = if let Some((user, pass)) = credentials {
            builder.credentials(Credentials::new(user, pass.expose_secret().to_owned()))
        } else {
            builder
        };
        Ok(Self {
            smtp: builder.build(),
            from,
            to,
        })
    }
}
#[async_trait]
impl Notifier for SmtpNotifier {
    fn name(&self) -> &'static str {
        "smtp"
    }
    async fn send(&self, title: &str, body: &str) -> Result<(), SwuError> {
        if title.chars().any(char::is_control) {
            return Err(config());
        }
        let msg = Message::builder()
            .from(self.from.clone())
            .to(self.to.clone())
            .subject(title)
            .body(body.to_owned())
            .map_err(|_| config())?;
        tokio::time::timeout(TIMEOUT, self.smtp.send(msg))
            .await
            .map_err(|_| failure())?
            .map_err(|_| failure())?;
        Ok(())
    }
}

#[derive(Debug, Serialize)]
pub struct ChannelResult {
    pub channel: &'static str,
    pub delivered: bool,
}
pub async fn dispatch(
    channels: &[Box<dyn Notifier>],
    title: &str,
    body: &str,
) -> Vec<ChannelResult> {
    let mut results = Vec::with_capacity(channels.len());
    for channel in channels {
        results.push(ChannelResult {
            channel: channel.name(),
            delivered: channel.send(title, body).await.is_ok(),
        });
    }
    results
}

pub fn configured_channels() -> Result<Vec<Box<dyn Notifier>>, SwuError> {
    fn env(name: &str) -> Result<Option<String>, SwuError> {
        match std::env::var(name) {
            Ok(s) if !s.trim().is_empty() => Ok(Some(s)),
            Err(std::env::VarError::NotPresent) => Ok(None),
            _ => Err(config()),
        }
    }
    let mut channels: Vec<Box<dyn Notifier>> = Vec::new();
    match (env("SWU_TELEGRAM_BOT_TOKEN")?, env("SWU_TELEGRAM_CHAT_ID")?) {
        (None, None) => {}
        (Some(token), Some(chat)) => channels.push(Box::new(TelegramNotifier::new(
            "https://api.telegram.org",
            token.into(),
            chat.into(),
        )?)),
        _ => return Err(config()),
    }
    let template = env("SWU_WEBHOOK_TEMPLATE")?
        .map(|s| serde_json::from_str(&s))
        .transpose()
        .map_err(|_| config())?;
    let headers = env("SWU_WEBHOOK_HEADERS")?
        .map(|s| serde_json::from_str(&s))
        .transpose()
        .map_err(|_| config())?;
    match env("SWU_WEBHOOK_URL")? {
        Some(url) => channels.push(Box::new(WebhookNotifier::new(
            &url,
            headers.unwrap_or_default(),
            template,
        )?)),
        None if headers.is_some() || template.is_some() => return Err(config()),
        None => {}
    }
    let user = env("SWU_SMTP_USERNAME")?;
    let pass = env("SWU_SMTP_PASSWORD")?;
    let auth = match (user, pass) {
        (Some(user), Some(pass)) => Some((user, SecretString::new(pass))),
        (None, None) => None,
        _ => return Err(config()),
    };
    let port = env("SWU_SMTP_PORT")?
        .map(|s| s.parse::<u16>())
        .transpose()
        .map_err(|_| config())?;
    match (
        env("SWU_SMTP_HOST")?,
        env("SWU_SMTP_FROM")?,
        env("SWU_SMTP_TO")?,
    ) {
        (None, None, None) if port.is_none() && auth.is_none() => {}
        (Some(host), Some(from), Some(to)) => channels.push(Box::new(SmtpNotifier::new(
            &host,
            port.unwrap_or(587),
            &from,
            &to,
            auth,
        )?)),
        _ => return Err(config()),
    }
    Ok(channels)
}
