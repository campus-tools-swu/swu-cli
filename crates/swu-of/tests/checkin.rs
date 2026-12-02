use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Mutex, time::Duration};
use swu_core::*;
use swu_of::*;
use wiremock::{
    Mock, MockServer, Request, ResponseTemplate,
    matchers::{body_json, header, method, path, query_param},
};

const API: &str = "/gateway/fighter-baida/api/";
#[derive(Default)]
struct Store {
    attempts: Mutex<Vec<AttemptEntry>>,
    coords: Mutex<BTreeMap<String, CoordinateRecord>>,
}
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
        self.attempts.lock().unwrap().push(entry);
        Ok(())
    }
}
impl CoordinateHistoryStore for Store {
    fn latest(&self, building: &str) -> Result<Option<CoordinateRecord>, SwuError> {
        Ok(self.coords.lock().unwrap().get(building).cloned())
    }
    fn remember(&self, building: &str, record: &CoordinateRecord) -> Result<(), SwuError> {
        self.coords
            .lock()
            .unwrap()
            .insert(building.into(), record.clone());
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
        .and(|req: &Request| {
            let Ok(v) = serde_json::from_slice::<Value>(&req.body) else {
                return false;
            };
            let m = &v["mapData"];
            m["latitude"] == json!(29.81)
                && m["longitude"] == json!(106.42)
                && m["address"] == json!("测试楼")
                && m["errorCode"] == json!(0)
                && m["locationType"] == json!(5)
                && m["accuracy"] == json!(30)
                && m["provider"] == json!("lbs")
                && m["cityAdCode"] == json!("023")
                && m["districtAdCode"] == json!("500109")
                && m["time"].is_i64()
        })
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
        store.attempts.lock().unwrap()[0].status_code,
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
            .and(|req: &Request| {
                let Ok(v) = serde_json::from_slice::<Value>(&req.body) else {
                    return false;
                };
                let q = &v["qddz"];
                q["latitude"] == json!(29.81)
                    && q["longitude"] == json!(106.42)
                    && q["address"] == json!("测试楼")
                    && q["isArea"] == json!(true)
                    && q["cityAdCode"] == json!("023")
                    && q["districtAdCode"] == json!("500109")
                    && q["provider"] == json!("lbs")
                    && q["tip"] == json!("当前在签到范围内")
            })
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
        let attempts = store.attempts.lock().unwrap();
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
async fn dorm_coordinates_record_and_fallback_to_history() {
    let server = MockServer::start().await;
    profile(&server).await;
    leaves(&server, json!([])).await;
    task(&server).await;
    mock("cqlc/getDormitory", "POST")
        .and(body_json(json!({})))
        .respond_with(ok(json!({
            "columnList": [
                {"prop": "qsqddd", "value": "测试楼"},
                {"prop": "qdbj", "value": "101"},
                {"prop": "qddz", "latitude": "29.81", "longitude": 106.42}
            ]
        })))
        .mount(&server)
        .await;
    verify(&server, json!(true)).await;
    let store = Store::default();
    let outcome = CheckinService::new(&client(&server), "student")
        .probe_with_history(None, Some(&store))
        .await
        .unwrap();
    assert_eq!(outcome, CheckinOutcome::Ready);
    let saved = store.latest("测试楼").unwrap().unwrap();
    assert_eq!(
        (saved.lat, saved.lon, saved.source),
        (29.81, 106.42, CoordinateSource::Official)
    );

    // When the school omits coordinates later, history fallback resolves them and still verifies.
    let server2 = MockServer::start().await;
    pending(&server2).await;
    verify(&server2, json!(true)).await;
    let outcome2 = CheckinService::new(&client(&server2), "student")
        .probe_with_history(None, Some(&store))
        .await
        .unwrap();
    assert_eq!(outcome2, CheckinOutcome::Ready);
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

async fn dorm_for(server: &MockServer, building: &str, coords: Option<(f64, f64)>) {
    let qddz = match coords {
        Some((lat, lon)) => json!({"prop": "qddz", "latitude": lat, "longitude": lon}),
        None => json!({"prop": "qddz", "latitude": 0, "longitude": 0}),
    };
    mock("cqlc/getDormitory", "POST")
        .and(body_json(json!({})))
        .respond_with(ok(json!({
            "columnList": [
                {"prop": "qsqddd", "value": building},
                {"prop": "qdbj", "value": "101"},
                qddz
            ]
        })))
        .mount(server)
        .await;
}

async fn verify_at(
    server: &MockServer,
    expected: Coordinates,
    expected_address: &str,
    expected_district: &str,
) {
    let address = expected_address.to_owned();
    let district = expected_district.to_owned();
    mock("cqlc/verify", "POST")
        .and(query_param(
            "businessKey",
            "d7402bfaebf411f1b5760242ac130002",
        ))
        .and(move |req: &Request| {
            let Ok(v) = serde_json::from_slice::<Value>(&req.body) else {
                return false;
            };
            let m = &v["mapData"];
            let lat_ok = m["latitude"]
                .as_f64()
                .is_some_and(|v| (v - expected.latitude()).abs() < 1e-9);
            let lon_ok = m["longitude"]
                .as_f64()
                .is_some_and(|v| (v - expected.longitude()).abs() < 1e-9);
            lat_ok
                && lon_ok
                && m["address"] == json!(address)
                && m["districtAdCode"] == json!(district)
        })
        .respond_with(ok(json!({"isArea": true, "tip": "ok"})))
        .expect(1)
        .mount(server)
        .await;
}

#[tokio::test]
async fn three_tier_fallback_records_geocoder_and_falls_back_to_history() {
    let building = "橘园三舍";
    let expected = Coordinates::new(29.8200, 106.4250).unwrap();
    let store = Store::default();

    // Tier 2: school omits coords -> Amap succeeds and persists to history.
    let of1 = MockServer::start().await;
    profile(&of1).await;
    leaves(&of1, json!([])).await;
    task(&of1).await;
    dorm_for(&of1, building, None).await;
    verify_at(&of1, expected, building, "500109").await;

    let geo1 = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/amap"))
        .and(query_param("address", building))
        .and(query_param("city", "重庆"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "status": "1",
            "geocodes": [{
                "level": "兴趣点",
                "district": "北碚区",
                "formatted_address": "重庆市北碚区西南大学橘园三舍",
                "location": "106.4250,29.8200"
            }]
        })))
        .expect(1)
        .mount(&geo1)
        .await;
    let geocoder1 = Geocoder::with_urls(
        &format!("{}/amap", geo1.uri()),
        &format!("{}/nominatim", geo1.uri()),
        Some("amap-key".into()),
        Duration::from_secs(2),
    )
    .unwrap();

    let outcome1 = CheckinService::new(&client(&of1), "student")
        .probe_with_fallback(None, Some(&geocoder1), Some(&store))
        .await
        .unwrap();
    assert_eq!(outcome1, CheckinOutcome::Ready);
    let saved = store.latest(building).unwrap().unwrap();
    assert_eq!(
        (saved.lat, saved.lon, saved.source),
        (29.8200, 106.4250, CoordinateSource::Amap)
    );

    // Tier 3: school still omits coords AND map geocoder fails -> history fallback succeeds in probe & run.
    let geo_down = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/amap"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&geo_down)
        .await;
    Mock::given(method("GET"))
        .and(path("/nominatim"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&geo_down)
        .await;
    let geocoder_down = Geocoder::with_urls(
        &format!("{}/amap", geo_down.uri()),
        &format!("{}/nominatim", geo_down.uri()),
        Some("amap-key".into()),
        Duration::from_secs(2),
    )
    .unwrap();

    let of2 = MockServer::start().await;
    profile(&of2).await;
    leaves(&of2, json!([])).await;
    task(&of2).await;
    dorm_for(&of2, building, None).await;
    verify_at(&of2, expected, building, "500109").await;
    let outcome2 = CheckinService::new(&client(&of2), "student")
        .probe_with_fallback(None, Some(&geocoder_down), Some(&store))
        .await
        .unwrap();
    assert_eq!(outcome2, CheckinOutcome::Ready);

    // Run also succeeds via history fallback when geocoder fails.
    let of3 = MockServer::start().await;
    profile(&of3).await;
    leaves(&of3, json!([])).await;
    task(&of3).await;
    dorm_for(&of3, building, None).await;
    verify_at(&of3, expected, building, "500109").await;
    mock("form-instance/save", "POST")
        .and(query_param("formId", "form"))
        .and(query_param("isSubmitProcess", "false"))
        .respond_with(ok(json!({})))
        .expect(1)
        .mount(&of3)
        .await;
    mock("cqtj/getTransitionByToday", "POST")
        .respond_with(ok(
            json!({"records":[{"id":7,"formId":"form","qdzt":"已签到"}]}),
        ))
        .expect(1)
        .mount(&of3)
        .await;
    let guard = store.try_acquire("local-profile").unwrap();
    let outcome3 = CheckinService::new(&client(&of3), "student")
        .run_locked_with_fallback(
            None,
            guard,
            &store,
            Some(&geocoder_down),
            Some(&store),
            "local-profile",
        )
        .await
        .unwrap();
    assert_eq!(outcome3, CheckinOutcome::Confirmed);
}

#[tokio::test]
async fn three_tier_fallback_uses_nominatim_osm_for_rongchang_and_skips_when_official_present() {
    let building = "西南大学（荣昌校区）桃园2舍";
    let expected = wgs84_to_gcj02(29.4050, 105.5900).unwrap();
    let store = Store::default();

    let of = MockServer::start().await;
    profile(&of).await;
    leaves(&of, json!([])).await;
    task(&of).await;
    dorm_for(&of, building, None).await;
    verify_at(&of, expected, building, "500153").await;

    let geo = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/nominatim"))
        .and(query_param("q", "荣昌 桃园二舍"))
        .and(query_param("viewbox", RONGCHANG_CAMPUS.viewbox))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "category": "building",
            "type": "dormitory",
            "name": "桃园二舍",
            "display_name": "桃园二舍, 荣昌区, 重庆市, 中国",
            "lat": "29.4050",
            "lon": "105.5900"
        }])))
        .expect(1)
        .mount(&geo)
        .await;
    let geocoder = Geocoder::with_urls(
        &format!("{}/amap", geo.uri()),
        &format!("{}/nominatim", geo.uri()),
        None,
        Duration::from_secs(2),
    )
    .unwrap();

    let outcome = CheckinService::new(&client(&of), "student")
        .probe_with_fallback(None, Some(&geocoder), Some(&store))
        .await
        .unwrap();
    assert_eq!(outcome, CheckinOutcome::Ready);
    let saved = store.latest(building).unwrap().unwrap();
    assert_eq!(saved.source, CoordinateSource::Osm);
    assert!((saved.lat - expected.latitude()).abs() < 1e-9);
    assert!((saved.lon - expected.longitude()).abs() < 1e-9);

    // When official coordinates exist, geocoder is never invoked.
    let of_official = MockServer::start().await;
    profile(&of_official).await;
    leaves(&of_official, json!([])).await;
    task(&of_official).await;
    dorm_for(&of_official, building, Some((29.401, 105.591))).await;
    verify_at(
        &of_official,
        Coordinates::new(29.401, 105.591).unwrap(),
        building,
        "500153",
    )
    .await;
    let geo_unused = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&geo_unused)
        .await;
    let unused_geocoder = Geocoder::with_urls(
        &format!("{}/amap", geo_unused.uri()),
        &format!("{}/nominatim", geo_unused.uri()),
        Some("k".into()),
        Duration::from_secs(2),
    )
    .unwrap();
    let outcome_official = CheckinService::new(&client(&of_official), "student")
        .probe_with_fallback(None, Some(&unused_geocoder), Some(&store))
        .await
        .unwrap();
    assert_eq!(outcome_official, CheckinOutcome::Ready);
}

#[tokio::test]
async fn unresolved_coordinates_fail_with_needs_location_or_config_error() {
    let store = Store::default();
    let geo = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&geo)
        .await;
    let geocoder = Geocoder::with_urls(
        &format!("{}/amap", geo.uri()),
        &format!("{}/nominatim", geo.uri()),
        None,
        Duration::from_secs(2),
    )
    .unwrap();

    let of1 = MockServer::start().await;
    profile(&of1).await;
    leaves(&of1, json!([])).await;
    task(&of1).await;
    dorm_for(&of1, "橘园三舍", None).await;
    assert_eq!(
        CheckinService::new(&client(&of1), "student")
            .probe_with_fallback(None, Some(&geocoder), Some(&store))
            .await
            .unwrap(),
        CheckinOutcome::NeedsLocation
    );

    let of2 = MockServer::start().await;
    profile(&of2).await;
    leaves(&of2, json!([])).await;
    task(&of2).await;
    dorm_for(&of2, "橘园三舍", None).await;
    let guard = store.try_acquire("local-profile").unwrap();
    let err = CheckinService::new(&client(&of2), "student")
        .run_locked_with_fallback(
            None,
            guard,
            &store,
            Some(&geocoder),
            Some(&store),
            "local-profile",
        )
        .await
        .unwrap_err();
    assert_eq!(err.category, ErrorCategory::ConfigError);
    assert_eq!(err.stage, "location");
}
