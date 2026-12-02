use serde_json::json;
use std::time::Duration;
use swu_core::SecretString;
use swu_of::{OfClient, OfDormProvider};
use swu_utility::UtilityClient;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_string_contains, header, method, path, query_param},
};

#[tokio::test]
async fn of_dorm_provider_selects_utility_room_without_forwarding_of_token() {
    let office = MockServer::start().await;
    let utility = MockServer::start().await;
    let token = "office-only-fixture";
    Mock::given(method("POST")).and(path("/gateway/fighter-baida/api/cqlc/getDormitory"))
        .and(header("fighter-auth-token",token))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"code":"200","data":{"columnList":[{"prop":"qsqddd","value":"桃园十二舍"},{"prop":"qdbj","value":"7"}]}}))).expect(1).mount(&office).await;
    Mock::given(method("GET")).and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<select id=buildid><option value=t12>桃园12栋</option><option value=t2>桃园2栋</option></select>"))
        .expect(2).mount(&utility).await;
    Mock::given(method("POST"))
        .and(path("/account.do"))
        .and(query_param("command", "login"))
        .and(body_string_contains("roomcode=0007"))
        .and(body_string_contains("buildid=t12"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&utility)
        .await;
    Mock::given(path("/basicmessage.do")).respond_with(ResponseTemplate::new(200).set_body_string("<table class='bor_roundtable mrg_x10'><tr><td>目前剩余金额</td><td>24.00元</td></tr></table>")).expect(1).mount(&utility).await;
    for endpoint in ["/balance.do", "/payment.do"] {
        Mock::given(path(endpoint))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                "<table class=bor_roundtable><tr><th>日期</th><th>金额</th></tr></table>",
            ))
            .expect(1)
            .mount(&utility)
            .await;
    }
    let timeout = Duration::from_secs(5);
    let of = OfClient::with_base_url(SecretString::new(token), &office.uri(), timeout).unwrap();
    let client = UtilityClient::new(&utility.uri(), timeout).unwrap();
    let result = client
        .query_auto(&OfDormProvider::new(&of), 1)
        .await
        .unwrap();
    assert_eq!(result.basic.current_remaining_amount, Some(24.0));
    assert!(result.daily.records.is_empty());
    for req in utility.received_requests().await.unwrap() {
        assert!(!req.headers.contains_key("fighter-auth-token"));
        assert!(!String::from_utf8_lossy(&req.body).contains(token));
    }
}
