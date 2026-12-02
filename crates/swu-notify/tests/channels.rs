use serde_json::json;
use std::collections::BTreeMap;
use swu_core::*;
use swu_notify::*;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_json, method, path},
};

#[test]
fn summary_is_typed_and_does_not_echo_untrusted_record_fields() {
    let mut r = DailyStatusRecord {
        date: "synthetic-secret".into(),
        attempts: vec![],
    };
    assert!(daily_summary(&r).contains("暂无查寝记录"));
    r.attempts.push(AttemptEntry {
        timestamp: 0,
        status_code: AttemptStatus::Success,
        stage: AttemptStage::Complete,
        category: None,
    });
    let s = daily_summary(&r);
    assert!(s.contains("确认成功"));
    assert!(!s.contains(&r.date));
}

#[test]
fn rejects_invalid_transport_and_header_injection() {
    assert!(WebhookNotifier::new("http://example.org", BTreeMap::new(), None).is_err());
    assert!(
        WebhookNotifier::new(
            "https://example.org",
            BTreeMap::from([("X-Note".into(), "foo\r\nHost: bad".into())]),
            None
        )
        .is_err()
    );
    assert!(
        SmtpNotifier::new(
            "localhost",
            587,
            "a@example.org\r\nCc: c@example.org",
            "b@example.org",
            None
        )
        .is_err()
    );
    assert!(SmtpNotifier::new("localhost", 25, "a@example.org", "b@example.org", None).is_err());
}
#[tokio::test]
async fn telegram_error_is_redacted_and_webhook_still_delivers() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/bot123:test/sendMessage"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"ok":false,"description":"canary-secret"})),
        )
        .expect(1)
        .mount(&s)
        .await;
    let title = "a\"b";
    let body = "{title} literal";
    Mock::given(method("POST"))
        .and(path("/hook"))
        .and(body_json(
            json!({"payload":{"message":format!("{title} / {body}")}}),
        ))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&s)
        .await;
    let channels: Vec<Box<dyn Notifier>> = vec![
        Box::new(TelegramNotifier::new(&s.uri(), "123:test".into(), "chat".into()).unwrap()),
        Box::new(
            WebhookNotifier::new(
                &format!("{}/hook", s.uri()),
                BTreeMap::new(),
                Some(json!({"payload":{"message":"{title} / {body}"}})),
            )
            .unwrap(),
        ),
    ];
    let out = dispatch(&channels, title, body).await;
    assert!(!out[0].delivered && out[1].delivered);
    assert!(!serde_json::to_string(&out).unwrap().contains("canary"));
}
#[tokio::test]
async fn redirected_webhook_stops_before_second_request() {
    let a = MockServer::start().await;
    let b = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(307).insert_header("Location", b.uri()))
        .expect(1)
        .mount(&a)
        .await;
    let n = WebhookNotifier::new(&a.uri(), BTreeMap::new(), None).unwrap();
    assert!(n.send("title", "body").await.is_err());
    assert!(b.received_requests().await.unwrap().is_empty());
}
