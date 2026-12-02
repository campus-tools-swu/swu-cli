use super::*;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_string_contains, header, method, path, query_param},
};

fn client(server: &MockServer) -> UtilityClient {
    UtilityClient::new(&server.uri(), Duration::from_secs(3)).unwrap()
}
fn html(text: &str) -> ResponseTemplate {
    let (bytes, _, _) = GB18030.encode(text);
    ResponseTemplate::new(200).set_body_bytes(bytes.into_owned())
}
fn record_page(value: &str, count: u8, summary: bool) -> String {
    let month = if summary {
        "<table class='bor_roundtable mrg_x30'><tr><td>月初余额</td></tr><tr><td>40</td></tr></table>"
    } else {
        ""
    };
    format!(
        "{month}<table class='bor_roundtable'><tr><td>日期</td><td>金额</td></tr><tr><td>{value}</td><td>30</td></tr></table><span>共 {count} 页</span>"
    )
}
#[tokio::test]
async fn loads_buildings_and_deduplicates() {
    let s = MockServer::start().await;
    Mock::given(path("/")).respond_with(html("<select id='buildid'><option value='0'>请选择</option><option value='8'>桃园八舍</option><option value='8'>桃园八舍</option></select>")).mount(&s).await;
    let buildings = client(&s).fetch_buildings().await.unwrap();
    assert_eq!(buildings.len(), 1);
    assert_eq!(buildings[0].name, "桃园八舍");
}
#[test]
fn building_match_fails_closed() {
    let mut options = vec![
        BuildingOption {
            id: "20".into(),
            name: "桃园二十舍".into(),
        },
        BuildingOption {
            id: "10".into(),
            name: "桃园十舍".into(),
        },
    ];
    assert_eq!(resolve_building_id("桃园20栋", &options).unwrap(), "20");
    assert_eq!(
        resolve_building_id("不存在", &options)
            .unwrap_err()
            .candidates
            .len(),
        2
    );
    options.push(BuildingOption {
        id: "x".into(),
        name: "桃园20号楼".into(),
    });
    assert_eq!(
        resolve_building_id("桃园20栋", &options)
            .unwrap_err()
            .candidates
            .len(),
        2
    );
}
#[tokio::test]
async fn query_uses_session_and_collects_pages() {
    let s = MockServer::start().await;
    Mock::given(path("/"))
        .respond_with(ResponseTemplate::new(200).insert_header("set-cookie", "sid=room; Path=/"))
        .expect(1)
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/account.do"))
        .and(query_param("command", "login"))
        .and(header("cookie", "sid=room"))
        .and(body_string_contains("roomcode=0002"))
        .and(body_string_contains("buildid=20"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&s)
        .await;
    Mock::given(path("/basicmessage.do")).and(header("cookie","sid=room")).respond_with(html("<table class='bor_roundtable mrg_x10'><tr><td>目前剩余金额：</td><td>39.50 元</td><td>电表表号：</td><td>00001</td></tr></table>")).mount(&s).await;
    for p in ["/balance.do", "/payment.do"] {
        Mock::given(path(p))
            .and(query_param("page", "2"))
            .respond_with(html(&record_page("第二天", 2, false)))
            .with_priority(1)
            .expect(1)
            .mount(&s)
            .await;
        Mock::given(path(p))
            .respond_with(html(&record_page("第一天", 2, p == "/balance.do")))
            .with_priority(2)
            .expect(1)
            .mount(&s)
            .await;
    }
    let data = client(&s).query_utility("20", "2", 4).await.unwrap();
    assert_eq!(data.basic.current_remaining_amount, Some(39.50));
    assert_eq!(data.basic.fields["电表表号"], "00001");
    assert_eq!(data.month_summary.unwrap()["月初余额"], "40");
    assert_eq!(data.daily.records[1]["日期"], "第二天");
    assert_eq!(data.payments.records.len(), 2);
}
#[tokio::test]
async fn off_campus_and_redirect_errors_do_not_retry() {
    for (reply, category) in [
        (
            ResponseTemplate::new(400),
            ErrorCategory::CampusNetworkRequired,
        ),
        (
            ResponseTemplate::new(302).insert_header("location", "/elsewhere"),
            ErrorCategory::NetworkError,
        ),
    ] {
        let s = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(reply)
            .expect(1)
            .mount(&s)
            .await;
        assert_eq!(
            client(&s).fetch_buildings().await.unwrap_err().category,
            category
        );
    }
}
#[test]
fn explicit_charset_overrides_utf8_guess() {
    assert_eq!(
        decode(&[0xc2, 0xa3], "text/html; charset=\"windows-1252\"").unwrap(),
        "Â£"
    );
    assert_eq!(decode("余额".as_bytes(), "").unwrap(), "余额");
}
