use crate::{Result, changed, changed_at, page_changed, page_changed_at, rejected_at};
use base64::{Engine, engine::general_purpose::STANDARD};
use scraper::{ElementRef, Html, Selector};
use std::collections::{BTreeMap, BTreeSet};
use url::Url;

pub(crate) const ENTRY: &str = "/cas/oauth/login/SWU_CAS2_FEDERAL";
pub(crate) const OF_CALLBACK: &str = "/cas/oauth/callback/SWU_CAS2_FEDERAL";
pub(crate) const RETURN: &str = "/gateway/fighter-middle/api/integrate/uaap/cas/resolve-cas-return";
pub(crate) const EXCHANGE: &str = "/gateway/fighter-middle/api/integrate/uaap/cas/exchange-token";
pub(crate) const JW_ENTRY: &str = "/sso/zllogin";
pub(crate) const JW_HOME: &str = "/jwglxt/xtgl/index_initMenu.html";
pub(crate) const JW_PROFILE: &str = "/jwglxt/xsxxxggl/xsxxwh_cxCkDgxsxx.html";
pub(crate) const JW_PROFILE_HTML: &str = "/jwglxt/xsxxxggl/xsgrxxwh_cxXsgrxx.html";
pub(crate) const CAS_LOGIN: &str = "/cas/login";
pub(crate) const CAS_AUTH: &str = "/cas/oauth2.0/authorize";
pub(crate) const CAS_CALLBACK: &str = "/cas/oauth2.0/callbackAuthorize";
pub(crate) const AUTHORIZE: &str = "/am/oauth2/authorize";
pub(crate) const LOGIN: &str = "/am/UI/Login";
pub(crate) const IMAGE: &str = "/am/validate.code";
pub(crate) type Fields = BTreeMap<String, String>;
pub(crate) fn params(url: &Url) -> Result<Fields> {
    let mut result = Fields::new();
    for (k, v) in url.query_pairs() {
        if result.insert(k.into_owned(), v.into_owned()).is_some() {
            return Err(changed());
        }
    }
    Ok(result)
}
pub(crate) fn required<'a>(q: &'a Fields, key: &str) -> Result<&'a str> {
    q.get(key)
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(changed)
}
#[derive(Clone)]
pub(crate) struct Sites {
    pub idm: Url,
    pub cas: Url,
    pub of: Url,
    pub jw: Url,
}
impl Sites {
    pub fn official() -> Result<Self> {
        let parse = |s| Url::parse(s).map_err(|_| changed());
        Ok(Self {
            idm: parse("https://idm.swu.edu.cn")?,
            cas: parse("https://uaaap.swu.edu.cn")?,
            of: parse("https://of.swu.edu.cn")?,
            jw: parse("https://jw.swu.edu.cn")?,
        })
    }
    pub fn normalize(&self, mut u: Url) -> Result<Url> {
        if u.scheme() == "http" && u.port().is_none() {
            let upgrade_idm =
                u.host_str() == Some("idm.swu.edu.cn") && matches!(u.path(), LOGIN | AUTHORIZE);
            let upgrade_jw = u.host_str() == Some("jw.swu.edu.cn")
                && (u.path() == JW_ENTRY || u.path().starts_with("/jwglxt/"));
            if upgrade_idm || upgrade_jw {
                u.set_scheme("https")
                    .map_err(|_| changed_at("auth.redirect.origin"))?;
            }
        }
        if !u.username().is_empty() || u.password().is_some() {
            return Err(changed_at("auth.redirect.userinfo"));
        }
        if ![&self.idm, &self.cas, &self.of, &self.jw]
            .iter()
            .any(|base| base.origin() == u.origin())
        {
            let stage = match (u.scheme(), u.host_str()) {
                ("http", Some("of.swu.edu.cn")) => "auth.redirect.http_of",
                ("http", Some("jw.swu.edu.cn")) => "auth.redirect.http_jw",
                ("http", Some("uaaap.swu.edu.cn")) => "auth.redirect.http_cas",
                ("http", Some("idm.swu.edu.cn")) => "auth.redirect.http_idm",
                (_, Some("of.swu.edu.cn")) => "auth.redirect.port_of",
                (_, Some("jw.swu.edu.cn")) => "auth.redirect.port_jw",
                (_, Some("uaaap.swu.edu.cn")) => "auth.redirect.port_cas",
                (_, Some("idm.swu.edu.cn")) => "auth.redirect.port_idm",
                (_, Some(h)) if h.ends_with(".swu.edu.cn") => "auth.redirect.host_swu",
                _ => "auth.redirect.origin",
            };
            return Err(changed_at(stage));
        }
        params(&u).map_err(|_| changed_at("auth.redirect.dup_param"))?;
        Ok(u)
    }
    pub fn matches(&self, u: &Url, site: &Url, path: &str) -> bool {
        u.origin() == site.origin()
            && u.path() == path
            && u.username().is_empty()
            && u.password().is_none()
    }
    pub fn check(&self, u: &Url, site: &Url, path: &str) -> Result<()> {
        if self.matches(u, site, path) && u.fragment().is_none() {
            Ok(())
        } else {
            Err(changed())
        }
    }
}
pub(crate) fn at(site: &Url, path: &str) -> Url {
    let mut url = site.clone();
    url.set_path(path);
    url
}
pub(crate) fn of_entry_url(sites: &Sites) -> Url {
    let mut service = at(&sites.of, RETURN);
    service
        .query_pairs_mut()
        .append_pair("next", sites.of.as_str());
    let mut entry = at(&sites.of, ENTRY);
    entry
        .query_pairs_mut()
        .append_pair("service", service.as_str());
    entry
}
pub(crate) fn transform_ticket(ticket: &str) -> String {
    ticket
        .chars()
        .map(|c| match c {
            '-' | ':' | '/' => c,
            '0'..='9' => char::from(b'0' + (c as u8 - b'0' + 5) % 10),
            'A'..='Z' => char::from(b'A' + (c as u8 - b'A' + 10) % 26),
            'a'..='z' => char::from(b'a' + (c as u8 - b'a' + 15) % 26),
            _ => c,
        })
        .collect()
}
pub(crate) fn build_of_callback_url(sites: &Sites, transformed_ticket: &str, state: &str) -> Url {
    let mut url = at(&sites.of, OF_CALLBACK);
    url.query_pairs_mut().extend_pairs([
        ("code", format!("{transformed_ticket}@@hxbeat")),
        ("state", state.to_owned()),
    ]);
    url
}
pub(crate) fn cas_callback_ticket(sites: &Sites, u: &Url) -> Option<String> {
    sites.check(u, &sites.cas, CAS_CALLBACK).ok()?;
    let q = params(u).ok()?;
    if q.len() != 1 {
        return None;
    }
    let ticket = required(&q, "ticket").ok()?;
    if ticket.len() <= 4096 && ticket.bytes().all(|c| c.is_ascii_graphic()) {
        Some(ticket.to_owned())
    } else {
        None
    }
}
fn percent_decode_path(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}
pub(crate) fn extract_ticket_landing(sites: &Sites, u: &Url) -> Option<String> {
    if u.origin() != sites.of.origin()
        || !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
    {
        return None;
    }
    let raw = u.path().strip_prefix("/&ticket=")?;
    if raw.is_empty() || raw.contains('/') {
        return None;
    }
    let decoded = percent_decode_path(raw)?;
    if !decoded.is_empty() && decoded.len() <= 4096 && decoded.bytes().all(|c| c.is_ascii_graphic())
    {
        Some(decoded)
    } else {
        None
    }
}
pub(crate) fn exact_goto(sites: &Sites, raw: &str, expected: &Url) -> Result<()> {
    let actual = sites.normalize(Url::parse(raw).map_err(|_| changed())?)?;
    sites.check(&actual, &sites.idm, AUTHORIZE)?;
    if params(&actual)? != params(expected)? {
        return Err(changed());
    }
    Ok(())
}
pub(crate) struct Form {
    pub fields: Fields,
    pub random: String,
}
fn one<'a>(doc: &'a Html, selector: &str) -> Result<ElementRef<'a>> {
    let selector = Selector::parse(selector).map_err(|_| page_changed())?;
    let mut matches = doc.select(&selector);
    let item = matches.next().ok_or_else(page_changed)?;
    if matches.next().is_some() {
        return Err(page_changed());
    }
    Ok(item)
}
pub(crate) fn login_form(sites: &Sites, page: &Url, html: &str, authorize: &Url) -> Result<Form> {
    let doc = Html::parse_document(html);
    let unique = one(&doc, "form[name=Login]")?;
    let form = unique.value();
    if !form
        .attr("method")
        .is_some_and(|s| s.eq_ignore_ascii_case("post"))
    {
        return Err(page_changed());
    }
    let exact = |s: Option<&str>, path: &str| -> Result<()> {
        let u = page
            .join(s.ok_or_else(page_changed)?)
            .map_err(|_| page_changed())?;
        sites.check(&u, &sites.idm, path)?;
        if u.query().is_some() {
            return Err(page_changed());
        }
        Ok(())
    };
    exact(form.attr("action"), LOGIN)?;
    exact(one(&doc, "img#kaptchaImage")?.attr("src"), IMAGE)?;
    let random = one(&doc, "input#codeRandom")?
        .attr("value")
        .filter(|s| !s.is_empty() && s.len() <= 128 && s.is_ascii())
        .ok_or_else(page_changed)?
        .to_owned();
    let selector = Selector::parse("input[name]").map_err(|_| page_changed())?;
    let mut fields = Fields::new();
    for input in unique.select(&selector) {
        let name = input.attr("name").ok_or_else(page_changed)?;
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
            || !input
                .attr("type")
                .is_some_and(|s| s.eq_ignore_ascii_case("hidden"))
            || fields
                .insert(name.into(), input.attr("value").unwrap_or("").to_owned())
                .is_some()
        {
            return Err(page_changed());
        }
    }
    if ![
        "IDToken1",
        "IDToken2",
        "IDToken3",
        "goto",
        "gotoOnFail",
        "SunQueryParamsString",
        "encoded",
        "validateCode",
        "gx_charset",
    ]
    .iter()
    .all(|k| fields.contains_key(*k))
        || required(&fields, "encoded")? != "true"
        || required(&fields, "SunQueryParamsString")?.is_empty()
    {
        return Err(page_changed());
    }
    let encoded = STANDARD
        .decode(required(&fields, "goto")?)
        .map_err(|_| page_changed())?;
    exact_goto(
        sites,
        std::str::from_utf8(&encoded).map_err(|_| page_changed())?,
        authorize,
    )?;
    Ok(Form { fields, random })
}
pub(crate) fn of_authorize(sites: &Sites, u: Url) -> Result<(Url, String)> {
    sites.check(&u, &sites.cas, CAS_AUTH)?;
    let mut q = params(&u)?;
    if q.len() != 5 || required(&q, "response_type")? != "code" {
        return Err(changed());
    }
    required(&q, "client_id")?;
    required(&q, "scope")?;
    let state = required(&q, "state")?.to_owned();
    if !(16..=512).contains(&state.len())
        || !state
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-._~".contains(&c))
    {
        return Err(changed());
    }
    let callback = Url::parse(required(&q, "redirect_uri")?).map_err(|_| changed())?;
    if callback != at(&sites.of, OF_CALLBACK) {
        return Err(changed());
    }
    // Preserve original order/encoding if the callback is already canonical.
    if q["redirect_uri"] == callback.as_str() {
        return Ok((u, state));
    }
    q.insert("redirect_uri".into(), callback.to_string());
    let mut clean = u;
    let pairs: Vec<_> = clean.query_pairs().map(|(k, _)| k.into_owned()).collect();
    clean
        .query_pairs_mut()
        .clear()
        .extend_pairs(pairs.iter().map(|k| (k, &q[k])));
    Ok((clean, state))
}
pub(crate) fn authorize_url(sites: &Sites, mut cas: Url) -> Url {
    cas.query_pairs_mut().append_pair("federalEnable", "true");
    let mut auth = at(&sites.idm, AUTHORIZE);
    auth.query_pairs_mut().extend_pairs([
        ("service", "initService"),
        ("response_type", "code"),
        ("client_id", "7c1zokoljl9bbiho6yuo"),
        ("scope", "uid cn userIdCode"),
        ("redirect_uri", cas.as_str()),
        ("decision", "Allow"),
    ]);
    auth
}
pub(crate) fn of_next_matches(sites: &Sites, raw: &str) -> bool {
    Url::parse(raw)
        .ok()
        .is_some_and(|u| sites.check(&u, &sites.of, "/").is_ok() && u.query().is_none())
}
pub(crate) fn issued_ticket(sites: &Sites, u: &Url) -> Result<String> {
    if let Some(ticket) = extract_ticket_landing(sites, u) {
        return Ok(ticket);
    }
    if !sites.matches(u, &sites.of, RETURN) {
        return Err(changed());
    }
    let q = params(u)?;
    if !of_next_matches(sites, required(&q, "next")?) {
        return Err(changed());
    }
    let ticket = if let Some(frag) = u.fragment() {
        let (p, encoded) = frag.split_once('?').ok_or_else(changed)?;
        if p != "/casLogin" || q.len() != 1 {
            return Err(changed());
        }
        let mut f = sites.of.clone();
        f.set_query(Some(encoded));
        let fields = params(&f)?;
        if fields.len() != 2 || required(&fields, "from")? != "/appCenter" {
            return Err(changed());
        }
        required(&fields, "ticket")?.to_owned()
    } else {
        if q.len() != 2 {
            return Err(changed());
        }
        required(&q, "ticket")?.to_owned()
    };
    if ticket.len() > 4096 || !ticket.bytes().all(|c| c.is_ascii_graphic()) {
        return Err(changed());
    }
    Ok(ticket)
}
pub(crate) fn has_identity_marker(html: &str) -> bool {
    let doc = Html::parse_document(html);
    Selector::parse("[name=identityDefault], #identityDefault")
        .ok()
        .is_some_and(|sel| doc.select(&sel).next().is_some())
}
pub(crate) fn select_identity(
    sites: &Sites,
    page: &Url,
    html: &str,
    goto: &str,
    preferred: Option<&str>,
) -> Result<Fields> {
    let id_err = || page_changed_at("auth.form.identity_parse");
    let doc = Html::parse_document(html);
    let marker =
        Selector::parse("[name=identityDefault], #identityDefault").map_err(|_| id_err())?;
    if doc.select(&marker).next().is_none() {
        return Err(id_err());
    }
    let form = one(&doc, "form[name=Login]").map_err(|_| id_err())?;
    if form
        .attr("method")
        .is_some_and(|v| !v.eq_ignore_ascii_case("post"))
    {
        return Err(id_err());
    }
    if let Some(action) = form.attr("action").filter(|v| !v.is_empty()) {
        let u = page.join(action).map_err(|_| id_err())?;
        sites.check(&u, &sites.idm, LOGIN).map_err(|_| id_err())?;
        if u.query().is_some() {
            return Err(id_err());
        }
    }
    let selector = Selector::parse("script").map_err(|_| id_err())?;
    let mut list = None;
    for script in doc.select(&selector) {
        let js = script.text().collect::<String>();
        for (offset, _) in js.match_indices("defaultCodes") {
            let before = js[..offset].trim_end();
            if !["var", "let", "const"]
                .iter()
                .any(|keyword| before.ends_with(keyword))
            {
                continue;
            }
            let rest = js[offset + "defaultCodes".len()..]
                .trim_start()
                .strip_prefix('=')
                .ok_or_else(id_err)?
                .trim_start();
            let quote = rest
                .chars()
                .next()
                .filter(|c| matches!(*c, '\'' | '"'))
                .ok_or_else(id_err)?;
            let (value, _) = rest[1..].split_once(quote).ok_or_else(id_err)?;
            if list.replace(value.to_owned()).is_some() {
                return Err(id_err());
            }
        }
    }
    let raw = list.ok_or_else(id_err)?;
    let mut choices = Vec::new();
    for item in raw.split(';').filter(|s| !s.trim().is_empty()) {
        let Some((code, label)) = item.split_once(':') else {
            continue;
        };
        let code = code.trim();
        if code.is_empty()
            || code.len() > 128
            || code.chars().any(char::is_control)
            || choices.iter().any(|(other, _)| *other == code)
        {
            return Err(id_err());
        }
        choices.push((code, label.trim()));
    }
    let selected = if let Some(pref) = preferred {
        choices
            .iter()
            .find(|(code, label)| *code == pref || *label == pref)
    } else {
        choices
            .iter()
            .find(|(code, label)| {
                ["yanjiusheng", "研究生", "硕士", "博士"]
                    .iter()
                    .any(|k| code.to_ascii_lowercase().contains(k) || label.contains(k))
            })
            .or_else(|| choices.first())
    }
    .ok_or_else(id_err)?
    .0;
    let mut fields = Fields::from([
        ("gotoOnFail".to_owned(), String::new()),
        ("SunQueryParamsString".to_owned(), String::new()),
        ("encoded".to_owned(), "true".to_owned()),
        ("gx_charset".to_owned(), "UTF-8".to_owned()),
    ]);
    let mut seen = std::collections::BTreeSet::new();
    let selector = Selector::parse("input[name]").map_err(|_| id_err())?;
    for input in form.select(&selector) {
        let name = input.attr("name").ok_or_else(id_err)?;
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
        {
            return Err(id_err());
        }
        let is_hidden = input
            .attr("type")
            .is_some_and(|v| v.eq_ignore_ascii_case("hidden"));
        let is_owned = matches!(name, "IDToken1" | "IDToken2" | "IDToken3" | "goto");
        if !is_hidden && !is_owned {
            continue;
        }
        if !seen.insert(name) {
            return Err(id_err());
        }
        if is_owned {
            continue;
        }
        fields.insert(name.to_owned(), input.attr("value").unwrap_or("").into());
    }
    for (k, v) in [
        ("IDToken1", selected),
        ("IDToken2", ""),
        ("IDToken3", ""),
        ("goto", goto),
    ] {
        fields.insert(k.into(), v.into());
    }
    Ok(fields)
}
pub(crate) fn is_jw_login_html(html: &str) -> bool {
    html.contains("<h5>用户登录</h5>") || html.contains("统一身份认证")
}
pub(crate) fn is_jw_perm_error_html(html: &str) -> bool {
    html.contains("无功能权限")
}
pub(crate) fn extract_jw_student_id(html: &str) -> Result<Option<String>> {
    let doc = Html::parse_document(html);
    let mut candidates = BTreeSet::new();
    let collect_text = |el: ElementRef<'_>| -> String {
        el.text()
            .collect::<String>()
            .replace('\u{a0}', " ")
            .trim()
            .to_owned()
    };
    if let Ok(sel) = Selector::parse("#col_xh p.form-control-static, #col_xh label.control-label") {
        for el in doc.select(&sel) {
            let value = collect_text(el);
            if !value.is_empty() {
                candidates.insert(value);
            }
        }
    }
    if let (Ok(group_sel), Ok(label_sel), Ok(static_sel)) = (
        Selector::parse("div.form-group"),
        Selector::parse("label"),
        Selector::parse("p.form-control-static"),
    ) {
        for group in doc.select(&group_sel) {
            let mut labels = group.select(&label_sel);
            let Some(first_label) = labels.next() else {
                continue;
            };
            let key = collect_text(first_label);
            let normalized = key
                .trim_start_matches('*')
                .trim_end_matches(['：', ':'])
                .trim();
            if normalized != "学号" {
                continue;
            }
            let value = group
                .select(&static_sel)
                .map(collect_text)
                .find(|v| !v.is_empty())
                .or_else(|| labels.map(collect_text).find(|v| !v.is_empty()));
            if let Some(value) = value {
                candidates.insert(value);
            }
        }
    }
    if let Ok(sel) =
        Selector::parse("input#sessionUserKey[value], input[name=sessionUserKey][value]")
    {
        for el in doc.select(&sel) {
            if let Some(value) = el.attr("value").map(str::trim).filter(|v| !v.is_empty()) {
                candidates.insert(value.to_owned());
            }
        }
    }
    match candidates.len() {
        0 => Ok(None),
        1 => Ok(candidates.into_iter().next()),
        _ => Err(rejected_at("auth.identity.jw_html_mismatch")),
    }
}
