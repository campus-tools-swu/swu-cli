use serde_json::{Value, json};
use std::{sync::Mutex, time::Duration};
use swu_core::*;
use swu_of::*;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_json, header, method, path, query_param},
};

const API: &str = "/gateway/fighter-baida/api/";
#[derive(Default)]
struct Store(Mutex<Vec<AttemptEntry>>);
impl RuntimeLockGuard for Store {}
impl RuntimeLockFactory for Store {
    fn try_acquire(&self, _: &str) -> Result<Box<dyn RuntimeLockGuard>, SwuError> {
        Ok(Box::new(Store::default()))
    }
}
impl StatusStore for Store {
    fn load_day(&self, _: &str, _: &str) -> Result<DailyStatusRecord, SwuError> {
        panic!("unexpected status read")
    }
    fn append(&self, _: &str, _: &str, entry: AttemptEntry) -> Result<(), SwuError> {
        self.0.lock().unwrap().push(entry);
        Ok(())
    }
}
fn coords() -> Coordinates {
    Coordinates::new(29.81, 106.42).unwrap()
}
fn client(server: &MockServer) -> OfClient {
    OfClient::with_base_url(
        "fixture-token".into(),
        &server.uri(),
        Duration::from_secs(2),
    )
    .unwrap()
}
fn mock(route: &str, verb: &str) -> wiremock::MockBuilder {
    Mock::given(method(verb))
        .and(path(format!("{API}{route}")))
        .and(header("fighter-auth-token", "fixture-token"))
}
fn ok(data: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({"code":200,"data":data}))
}
async fn profile(server: &MockServer) {
    Mock::given(path("/gateway/fighter-middle/api/auth/user"))
        .and(method("GET"))
        .and(query_param("appType", "fighter-portal"))
        .and(header("fighter-auth-token", "fixture-token"))
        .respond_with(ok(json!({"subject":{"username":"student"}})))
        .mount(server)
        .await;
}
async fn leaves(server: &MockServer, records: Value) {
    mock("xsqjxj/listSelfLeaveData", "GET")
        .and(query_param("pageSize", "100"))
        .respond_with(ok(json!({"records":records})))
        .mount(server)
        .await;
}
async fn dorm(server: &MockServer) {
    mock("cqlc/getDormitory","POST").and(body_json(json!({})))
        .respond_with(ok(json!({"columnList":[{"prop":"qsqddd","value":"测试楼"},{"prop":"qdbj","value":"101"},{"prop":"qddz","latitude":0,"longitude":0}]}))).mount(server).await;
}
async fn task(server: &MockServer) {
    mock("cqtj/getTransitionByToday", "POST")
        .respond_with(ok(
            json!({"records":[{"id":7,"formId":"form","qdzt":"未签到"}]}),
        ))
        .up_to_n_times(1)
        .with_priority(1)
        .expect(1)
        .mount(server)
        .await;
}
async fn verify(server: &MockServer, area: Value) {
    mock("cqlc/verify", "POST")
        .and(query_param(
            "businessKey",
            "d7402bfaebf411f1b5760242ac130002",
        ))
        .and(body_json(
            json!({"mapData":{"latitude":29.81,"longitude":106.42}}),
        ))
        .respond_with(ok(json!({"isArea":area,"tip":"sensitive-message"})))
        .expect(1)
        .mount(server)
        .await;
}
async fn pending(server: &MockServer) {
    profile(server).await;
    leaves(server, json!([])).await;
    task(server).await;
    dorm(server).await;
}
async fn run(client: &OfClient, store: &Store) -> Result<CheckinOutcome, SwuError> {
    CheckinService::new(client, "student")
        .run(coords(), store, store, "local-profile")
        .await
}
#[tokio::test]
async fn verified_points_must_belong_to_supported_campuses() {
    assert!(Coordinates::new(29.81, 106.42).is_ok());
    assert!(Coordinates::new(29.40, 105.60).is_ok());
    for pair in [(29.40, 106.42), (f64::NAN, 106.42), (29.81, f64::INFINITY)] {
        assert!(Coordinates::new(pair.0, pair.1).is_err());
    }
}
#[tokio::test]
async fn active_leave_stops_before_transition() {
    let server = MockServer::start().await;
    profile(&server).await;
    leaves(
        &server,
        json!([{"lcztmc":"已同意","kssj":"2000-01-01 00:00","jssj":"2100-01-01 00:00"}]),
    )
    .await;
    let store = Store::default();
    assert_eq!(
        run(&client(&server), &store).await.unwrap(),
        CheckinOutcome::OnLeave
    );
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
    assert_eq!(
        store.0.lock().unwrap()[0].status_code,
        AttemptStatus::OnLeave
    );
}
#[tokio::test]
async fn truncated_pagination_never_proves_absence() {
    let server = MockServer::start().await;
    profile(&server).await;
    leaves(&server, json!([{"lcztmc":"审核中"}])).await;
    assert_eq!(
        run(&client(&server), &Store::default())
            .await
            .unwrap_err()
            .stage,
        "leave"
    );
    let reqs = server.received_requests().await.unwrap();
    assert_eq!(reqs.len(), 21);
    assert_eq!(
        reqs.last().unwrap().url.query(),
        Some("pageNum=20&pageSize=100")
    );
}
#[tokio::test]
async fn expired_tokens_and_redirects_are_rejected_without_following() {
    for (response, category) in [
        (
            ResponseTemplate::new(200).set_body_json(json!({"code":"403","data":"secret"})),
            ErrorCategory::SessionExpired,
        ),
        (ResponseTemplate::new(401), ErrorCategory::SessionExpired),
        (
            ResponseTemplate::new(302).insert_header("location", "/elsewhere"),
            ErrorCategory::SchemaInvalid,
        ),
    ] {
        let server = MockServer::start().await;
        Mock::given(path("/gateway/fighter-middle/api/auth/user"))
            .respond_with(response)
            .expect(1)
            .mount(&server)
            .await;
        let err = client(&server).profile().await.unwrap_err();
        assert_eq!(err.category, category);
        assert!(!err.to_string().contains("secret"));
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }
}
#[tokio::test]
async fn verify_must_be_a_true_boolean() {
    for (value, category) in [
        (json!(false), ErrorCategory::LocationOutOfArea),
        (json!("true"), ErrorCategory::SchemaInvalid),
    ] {
        let server = MockServer::start().await;
        pending(&server).await;
        verify(&server, value).await;
        assert_eq!(
            run(&client(&server), &Store::default())
                .await
                .unwrap_err()
                .category,
            category
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 5);
    }
}
#[tokio::test]
async fn probe_does_not_infer_current_location_from_dorm() {
    let server = MockServer::start().await;
    pending(&server).await;
    assert_eq!(
        CheckinService::new(&client(&server), "student")
            .probe(None)
            .await
            .unwrap(),
        CheckinOutcome::NeedsLocation
    );
    assert_eq!(server.received_requests().await.unwrap().len(), 4);
}
#[tokio::test]
async fn readback_is_required_after_single_submit_even_if_transport_times_out() {
    for confirms in [true, false] {
        let server = MockServer::start().await;
        pending(&server).await;
        verify(&server, json!(true)).await;
        let reply = if confirms {
            ok(json!({})).set_delay(Duration::from_secs(2))
        } else {
            ok(json!({}))
        };
        mock("form-instance/save", "POST")
            .and(query_param("formId", "form"))
            .and(query_param("isSubmitProcess", "false"))
            .respond_with(reply)
            .expect(1)
            .mount(&server)
            .await;
        // A checked record for another task must never confirm our submit.
        let id = if confirms { 7 } else { 8 };
        mock("cqtj/getTransitionByToday", "POST")
            .respond_with(ok(
                json!({"records":[{"id":id,"formId":"form","qdzt":"已签到"}]}),
            ))
            .expect(if confirms { 1 } else { 4 })
            .mount(&server)
            .await;
        let client = OfClient::with_base_url(
            "fixture-token".into(),
            &server.uri(),
            Duration::from_millis(400),
        )
        .unwrap();
        let store = Store::default();
        let result = run(&client, &store).await;
        if confirms {
            assert_eq!(result.unwrap(), CheckinOutcome::Confirmed)
        } else {
            assert_eq!(result.unwrap_err().stage, "readback")
        }
        let attempts = store.0.lock().unwrap();
        assert_eq!(attempts.len(), 1);
        assert_eq!(
            attempts[0].status_code,
            if confirms {
                AttemptStatus::Success
            } else {
                AttemptStatus::Unconfirmed
            }
        );
    }
}
#[tokio::test]
async fn malformed_leave_and_identity_mismatch_fail_closed() {
    let server = MockServer::start().await;
    profile(&server).await;
    leaves(&server, json!([{"lcztmc":"future-enum"}])).await;
    let client = client(&server);
    let err = CheckinService::new(&client, "different")
        .probe(Some(coords()))
        .await
        .unwrap_err();
    assert_eq!(err.category, ErrorCategory::CredentialRejected);
    assert_eq!(
        run(&client, &Store::default()).await.unwrap_err().category,
        ErrorCategory::SchemaInvalid
    );
    assert_eq!(server.received_requests().await.unwrap().len(), 3);
}
