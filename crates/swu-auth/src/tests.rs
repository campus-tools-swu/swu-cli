use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::sync::atomic::{AtomicUsize, Ordering};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_string_contains, header, method, path, query_param},
};

struct Limiter(AtomicUsize);
impl AuthRateLimiter for Limiter {
    fn check_and_record(&self, digest: &str) -> Result<()> {
        assert_eq!(digest, hex::encode(Sha256::digest(b"test-person")));
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}
// The stub represents a person submitting the fixed test form. No image inference.
struct Input;
impl CaptchaSolver for Input {
    fn is_interactive(&self) -> bool {
        true
    }
    fn solve(&self, image: &[u8]) -> Result<CaptchaOutcome> {
        assert_eq!(image, b"challenge-image");
        Ok(CaptchaOutcome::Answer {
            code: "0000".into(),
            confidence: None,
        })
    }
}
#[test]
fn import_rejects_header_injection() {
    for bad in ["", " x", "abc\r\nX:1"] {
        assert!(validate_imported_of_token(bad).is_err())
    }
}
#[test]
fn protects_origins_and_normalizes_only_exact_legacy_targets() {
    let s = Sites::official().unwrap();
    for bad in [
        "https://idm.swu.edu.cn.example.org/am/UI/Login",
        "https://user@idm.swu.edu.cn/am/UI/Login",
        "http://idm.swu.edu.cn:443/am/UI/Login",
        "http://idm.swu.edu.cn/am/validate.code",
        "https://uaaap.swu.edu.cn/cas/login?a=1&a=2",
    ] {
        assert!(s.normalize(Url::parse(bad).unwrap()).is_err())
    }
    let good = s
        .normalize(Url::parse("http://idm.swu.edu.cn/am/UI/Login").unwrap())
        .unwrap();
    assert_eq!(good.scheme(), "https");
    let mut u = at(&s.cas, CAS_AUTH);
    u.query_pairs_mut().extend_pairs([
        ("state", "0123456789abcdef"),
        ("client_id", "app"),
        ("scope", "profile"),
        ("response_type", "code"),
        (
            "redirect_uri",
            "https://of.swu.edu.cn:443/cas/oauth/callback/SWU_CAS2_FEDERAL",
        ),
    ]);
    let (auth, state) = of_authorize(&s, u).unwrap();
    assert_eq!(state, "0123456789abcdef");
    assert_eq!(
        params(&auth).unwrap()["redirect_uri"],
        at(&s.of, OF_CALLBACK).as_str()
    );
}
fn page(auth: &Url) -> String {
    let mut fields = String::new();
    for field in [
        "IDToken1",
        "IDToken2",
        "IDToken3",
        "gotoOnFail",
        "gx_charset",
        "validateCode",
    ] {
        fields.push_str(&format!("<input type=hidden name={field}>"));
    }
    format!(
        r#"<form name="Login" method="post" action="{LOGIN}">{fields}<input type=hidden name=goto value="{}"><input type=hidden name=encoded value=true><input type=hidden name=SunQueryParamsString value=query></form><input id=codeRandom value="abcdefghijklmnopqrstuvwx"><img id=kaptchaImage src="{IMAGE}">"#,
        STANDARD.encode(auth.as_str())
    )
}
#[test]
fn rejects_cross_origin_form_and_unbound_goto() {
    let s = Sites::official().unwrap();
    let auth = authorize_url(&s, at(&s.cas, CAS_LOGIN));
    let html = page(&auth);
    let url = at(&s.idm, LOGIN);
    assert!(login_form(&s, &url, &html, &auth).is_ok());
    assert!(
        login_form(
            &s,
            &url,
            &html.replace(
                "action=\"/am/UI/Login",
                "action=\"https://other.test/am/UI/Login"
            ),
            &auth
        )
        .is_err()
    );
    assert!(login_form(&s, &url, &html, &at(&s.cas, CAS_CALLBACK)).is_err());
    assert!(login_form(&s, &url, &format!("{html}{html}"), &auth).is_err());
}
fn location(url: &Url) -> ResponseTemplate {
    ResponseTemplate::new(302).insert_header("Location", url.as_str())
}
#[tokio::test]
async fn authenticates_both_with_one_manual_form_and_uses_only_jw_cookies() {
    let mock = MockServer::start().await;
    let base = Url::parse(&mock.uri()).unwrap();
    let sites = Sites {
        idm: base.clone(),
        of: base.clone(),
        cas: base.clone(),
        jw: base.clone(),
    };
    let limiter = Arc::new(Limiter(AtomicUsize::new(0)));
    let mut engine =
        UnifiedAuthEngine::new(Arc::new(Input), limiter.clone(), Duration::from_secs(3)).unwrap();
    engine.sites = sites;
    let s = &engine.sites;
    let state = "0123456789abcdef";
    let mut oa = at(&base, CAS_AUTH);
    oa.query_pairs_mut().extend_pairs([
        ("client_id", "service"),
        ("scope", "profile"),
        ("state", state),
        ("response_type", "code"),
        ("redirect_uri", at(&base, OF_CALLBACK).as_str()),
    ]);
    let mut expected_service = at(&base, RETURN);
    expected_service
        .query_pairs_mut()
        .append_pair("next", base.as_str());
    Mock::given(path(ENTRY))
        .and(query_param("service", expected_service.as_str()))
        .respond_with(location(&oa))
        .mount(&mock)
        .await;
    let mut cas = at(&base, CAS_LOGIN);
    cas.query_pairs_mut().extend_pairs([
        ("service", at(&base, CAS_CALLBACK).as_str()),
        ("originalRequestUrl", oa.as_str()),
    ]);
    Mock::given(path(CAS_AUTH))
        .respond_with(location(&cas))
        .mount(&mock)
        .await;
    Mock::given(path(CAS_LOGIN))
        .and(query_param("service", at(&base, CAS_CALLBACK).as_str()))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("window.location.href = url + 'federalEnable=true';"),
        )
        .mount(&mock)
        .await;
    let auth = authorize_url(s, cas);
    let mut login = at(&base, LOGIN);
    login.query_pairs_mut().extend_pairs([
        ("service", "initService"),
        ("realm", "/"),
        ("goto", auth.as_str()),
    ]);
    Mock::given(path(AUTHORIZE))
        .respond_with(location(&login))
        .mount(&mock)
        .await;
    Mock::given(path(LOGIN))
        .and(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string(page(&auth)))
        .expect(1)
        .mount(&mock)
        .await;
    Mock::given(path(IMAGE))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(b"challenge-image".to_vec())
                .insert_header("Content-Type", "image/png"),
        )
        .expect(1)
        .mount(&mock)
        .await;
    let mut callback = at(&base, OF_CALLBACK);
    callback
        .query_pairs_mut()
        .extend_pairs([("state", state), ("code", "issued-code")]);
    Mock::given(path(LOGIN))
        .and(method("POST"))
        .and(body_string_contains("validateCode=0000"))
        .and(body_string_contains(format!(
            "IDToken2={}",
            des::encode("fixture-password", "abcdefghijklmnopqrstuvwx")
        )))
        .respond_with(
            location(&callback).insert_header("Set-Cookie", "sso=server-session; Path=/cas"),
        )
        .expect(1)
        .mount(&mock)
        .await;
    let mut landing = at(&base, RETURN);
    landing
        .query_pairs_mut()
        .extend_pairs([("next", base.as_str()), ("ticket", "issued-ticket")]);
    Mock::given(path(OF_CALLBACK))
        .respond_with(location(&landing))
        .mount(&mock)
        .await;
    Mock::given(path(EXCHANGE))
        .and(query_param("token", "issued-ticket"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"data":"office-fixture"})),
        )
        .mount(&mock)
        .await;
    Mock::given(path("/gateway/fighter-middle/api/auth/user"))
        .and(header("fighter-auth-token", "office-fixture"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({"data":{"subject":{"username":"test-person"}}})),
        )
        .mount(&mock)
        .await;
    let mut jw_cas = at(&base, CAS_LOGIN);
    jw_cas
        .query_pairs_mut()
        .append_pair("service", at(&base, JW_ENTRY).as_str());
    let mut jw_callback = at(&base, JW_ENTRY);
    jw_callback
        .query_pairs_mut()
        .append_pair("ticket", "issued-jw-ticket");
    Mock::given(path(JW_ENTRY))
        .and(query_param("ticket", "issued-jw-ticket"))
        .respond_with(
            location(&at(&base, JW_HOME))
                .insert_header("Set-Cookie", "JSESSIONID=jw-fixture; Path=/jwglxt"),
        )
        .with_priority(1)
        .mount(&mock)
        .await;
    Mock::given(path(JW_ENTRY))
        .respond_with(location(&jw_cas))
        .mount(&mock)
        .await;
    Mock::given(path(CAS_LOGIN))
        .and(query_param("service", at(&base, JW_ENTRY).as_str()))
        .and(header("Cookie", "sso=server-session"))
        .respond_with(location(&jw_callback))
        .expect(1)
        .mount(&mock)
        .await;
    Mock::given(path(JW_PROFILE))
        .and(method("POST"))
        .and(header("Cookie", "JSESSIONID=jw-fixture"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"xh":"test-person"})),
        )
        .mount(&mock)
        .await;
    let creds = AccountCredentials {
        username: "test-person".into(),
        password: "fixture-password".into(),
    };
    let (token, jw) = engine.authenticate_both(&creds).await.unwrap();
    assert_eq!(limiter.0.load(Ordering::SeqCst), 1);
    assert_eq!(token.expose_secret(), "office-fixture");
    assert_eq!(
        jw.cookies_json.expose_secret(),
        r#"{"JSESSIONID":"jw-fixture"}"#
    );
}
#[test]
fn chooses_only_server_advertised_identity_and_clears_credentials() {
    let html = r#"<form name="Login" method=post action="/am/UI/Login"><input id=identityDefault><input name=IDToken2 value=unexpected><input type=hidden name=encoded value=true></form><script>let defaultCodes = 'student:本科生;grad:研究生';</script>"#;
    let fields = select_identity(html, "bound-state", None).unwrap();
    assert_eq!(fields["IDToken1"], "grad");
    assert_eq!(fields["IDToken2"], "");
    assert_eq!(fields["goto"], "bound-state");
    assert_eq!(
        select_identity(html, "bound-state", Some("本科生")).unwrap()["IDToken1"],
        "student"
    );
    assert!(select_identity(html, "bound-state", Some("unknown")).is_err());
    assert!(
        select_identity(
            &html.replace("grad:研究生", "student:研究生"),
            "bound-state",
            None
        )
        .is_err()
    );
}
#[test]
fn transform_ticket_matches_swu_cipher() {
    assert_eq!(transform_ticket("ST-09AZaz:/"), "CD-54KJpo:/");
}
#[tokio::test]
async fn live_swu_412_callback_and_404_ticket_landing_succeeds() {
    let mock = MockServer::start().await;
    let base = Url::parse(&mock.uri()).unwrap();
    let sites = Sites {
        idm: base.clone(),
        cas: base.clone(),
        jw: base.clone(),
        of: base.clone(),
    };
    let mut engine = UnifiedAuthEngine::new(
        Arc::new(Input),
        Arc::new(Limiter(AtomicUsize::new(0))),
        Duration::from_secs(2),
    )
    .unwrap();
    engine.sites = sites;
    let state = "abcdefghijklmnop";
    let mut oa = at(&base, CAS_AUTH);
    oa.query_pairs_mut().extend_pairs([
        ("client_id", "cas6"),
        ("scope", "simple"),
        ("state", state),
        ("response_type", "code"),
        ("redirect_uri", at(&base, OF_CALLBACK).as_str()),
    ]);
    let mut cas = at(&base, CAS_LOGIN);
    cas.query_pairs_mut().extend_pairs([
        ("service", at(&base, CAS_CALLBACK).as_str()),
        ("originalRequestUrl", oa.as_str()),
    ]);
    let mut callback = at(&base, CAS_CALLBACK);
    callback
        .query_pairs_mut()
        .append_pair("ticket", "ST-1234-AbZy");
    let mut expected_service = at(&base, RETURN);
    expected_service
        .query_pairs_mut()
        .append_pair("next", base.as_str());
    Mock::given(path(ENTRY))
        .and(query_param("service", expected_service.as_str()))
        .respond_with(location(&oa))
        .expect(1)
        .mount(&mock)
        .await;
    for (path_value, next) in [(CAS_AUTH, cas), (CAS_LOGIN, callback)] {
        Mock::given(path(path_value))
            .respond_with(location(&next))
            .expect(1)
            .mount(&mock)
            .await;
    }
    Mock::given(path(CAS_CALLBACK))
        .and(query_param("ticket", "ST-1234-AbZy"))
        .respond_with(ResponseTemplate::new(412))
        .expect(1)
        .mount(&mock)
        .await;
    let expected_code = format!("{}@@hxbeat", transform_ticket("ST-1234-AbZy"));
    let landing = Url::parse(&format!(
        "{}/&ticket=FINAL+TICKET%2F1",
        base.as_str().trim_end_matches('/')
    ))
    .unwrap();
    Mock::given(path(OF_CALLBACK))
        .and(query_param("code", expected_code.as_str()))
        .and(query_param("state", state))
        .respond_with(location(&landing))
        .expect(1)
        .mount(&mock)
        .await;
    Mock::given(path("/&ticket=FINAL+TICKET%2F1"))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(&mock)
        .await;
    Mock::given(path(EXCHANGE))
        .and(query_param("token", "FINAL+TICKET/1"))
        .and(query_param("remember", "true"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({"data":"office-token-412"})),
        )
        .expect(1)
        .mount(&mock)
        .await;
    Mock::given(path("/gateway/fighter-middle/api/auth/user"))
        .and(header("fighter-auth-token", "office-token-412"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({"data":{"subject":{"username":"test-person"}}})),
        )
        .expect(1)
        .mount(&mock)
        .await;
    let creds = AccountCredentials {
        username: "test-person".into(),
        password: "test".into(),
    };
    let token = engine.authenticate_of(&creds).await.unwrap();
    assert_eq!(token.expose_secret(), "office-token-412");
}
#[tokio::test]
async fn invalid_412_without_ticket_fails_closed_without_leaking_body() {
    let mock = MockServer::start().await;
    let base = Url::parse(&mock.uri()).unwrap();
    let sites = Sites {
        idm: base.clone(),
        cas: base.clone(),
        jw: base.clone(),
        of: base.clone(),
    };
    let mut engine = UnifiedAuthEngine::new(
        Arc::new(Input),
        Arc::new(Limiter(AtomicUsize::new(0))),
        Duration::from_secs(2),
    )
    .unwrap();
    engine.sites = sites;
    let mut oa = at(&base, CAS_AUTH);
    oa.query_pairs_mut().extend_pairs([
        ("client_id", "service"),
        ("scope", "profile"),
        ("state", "abcdefghijklmnop"),
        ("response_type", "code"),
        ("redirect_uri", at(&base, OF_CALLBACK).as_str()),
    ]);
    let mut cas = at(&base, CAS_LOGIN);
    cas.query_pairs_mut().extend_pairs([
        ("service", at(&base, CAS_CALLBACK).as_str()),
        ("originalRequestUrl", oa.as_str()),
    ]);
    let callback = at(&base, CAS_CALLBACK);
    for (path_value, next) in [(ENTRY, oa), (CAS_AUTH, cas), (CAS_LOGIN, callback)] {
        Mock::given(path(path_value))
            .respond_with(location(&next))
            .expect(1)
            .mount(&mock)
            .await;
    }
    Mock::given(path(CAS_CALLBACK))
        .respond_with(ResponseTemplate::new(412).set_body_string("secret-marker"))
        .expect(1)
        .mount(&mock)
        .await;
    let creds = AccountCredentials {
        username: "test-person".into(),
        password: "test".into(),
    };
    let err = engine.authenticate_of(&creds).await.unwrap_err();
    assert_eq!(err.category, ErrorCategory::TicketFailed);
    assert!(!format!("{err:?}").contains("secret-marker"));
    assert_eq!(mock.received_requests().await.unwrap().len(), 4);
}
