use super::*;
use serde_json::json;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_string_contains, header, method, path},
};

async fn client() -> (MockServer, JwClient) {
    let server = MockServer::start().await;
    let credential = JwCredential {
        cookies_json: r#"{"session":"fixture"}"#.into(),
        student_id: None,
    };
    let client = JwClient::with_base(&credential, &server.uri(), Duration::from_secs(5)).unwrap();
    (server, client)
}
#[tokio::test]
async fn schedule_filters_and_form() {
    let (server, jw) = client().await;
    Mock::given(method("POST"))
        .and(path("/jwglxt/kbcx/xskbcx_cxXsKb.html"))
        .and(header("cookie", "session=fixture"))
        .and(body_string_contains("xqm=12"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({"kbList":[{"kcmc":"算法","zcd":"1-6周(单),8-12周(双)","xqj":"2","jc":"1-2节"}]}),
        ))
        .mount(&server)
        .await;
    let schedule = jw.schedule(2026, 2).await.unwrap();
    assert_eq!(schedule.courses[0].weeks, [1, 3, 5, 8, 10, 12]);
    assert_eq!(schedule.filter_day(3, 2)[0].sessions, [1, 2]);
    assert!(schedule.filter_week(2).is_empty());
    assert!(schedule.filter_day(3, 1).is_empty());
}
#[test]
fn calendar_boundaries() {
    let text = "<p>2026-2027学年1学期(2026-09-07至2027-01-10)</p>";
    for (d, week) in [
        ("2026-09-06", None),
        ("2026-09-07", Some(1)),
        ("2026-10-12", Some(6)),
        ("2027-01-10", Some(18)),
        ("2027-01-11", None),
    ] {
        assert_eq!(
            Calendar::parse(text, d.parse().unwrap())
                .unwrap()
                .current_week,
            week
        );
    }
}
#[tokio::test]
async fn grades_collect_pages_and_aggregate() {
    let (server, jw) = client().await;
    for (p, score, credit, point) in [(1, "85", 3, 3.5), (2, "50", 1, 0.0)] {
        Mock::given(path("/jwglxt/cjcx/cjcx_cxDgXscj.html")).and(body_string_contains(format!("queryModel.currentPage={p}"))).respond_with(ResponseTemplate::new(200).set_body_json(json!({"totalPage":2,"items":[{"kcmc":"课程","cj":score,"xf":credit,"jd":point,"kclbmc":"专业","kcxzmc":"必修"}]}))).mount(&server).await;
    }
    let credits = jw.credits(2026, 0).await.unwrap();
    assert_eq!(credits.total.earned, 3.0);
    assert_eq!(credits.by_category["专业"].weighted_gpa, Some(2.625));
    assert_eq!(credits.by_nature["必修"].attempted, 4.0);
}
#[tokio::test]
async fn session_expiry_and_redirects() {
    for (reply, category) in [
        (
            ResponseTemplate::new(200).set_body_string("<html><h5>用户登录</h5></html>"),
            ErrorCategory::SessionExpired,
        ),
        (
            ResponseTemplate::new(302).insert_header("location", "/login"),
            ErrorCategory::SessionExpired,
        ),
        (
            ResponseTemplate::new(302).insert_header("location", "/unexpected"),
            ErrorCategory::SchemaInvalid,
        ),
        (
            ResponseTemplate::new(200).set_body_string("canary"),
            ErrorCategory::SchemaInvalid,
        ),
    ] {
        let (server, jw) = client().await;
        Mock::given(method("POST"))
            .respond_with(reply)
            .expect(1)
            .mount(&server)
            .await;
        let err = jw.profile().await.unwrap_err();
        assert_eq!(err.category, category);
        assert!(!err.to_string().contains("canary"));
    }
}
#[tokio::test]
async fn classroom_masks_and_invalid_queries() {
    let (server, jw) = client().await;
    Mock::given(path("/jwglxt/cdjy/cdjy_cxKxcdlb.html"))
        .and(body_string_contains("zcd=5"))
        .and(body_string_contains("jcd=8193"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"items":[]})))
        .expect(1)
        .mount(&server)
        .await;
    assert!(
        jw.classrooms(2026, 1, "1", "", &[1, 1, 3], &[1], &[1, 14])
            .await
            .unwrap()
            .is_empty()
    );
    for (w, d, p) in [(20, 1, 1), (1, 0, 1), (1, 7, 15)] {
        assert_eq!(
            jw.classrooms(2026, 1, "1", "", &[w], &[d], &[p])
                .await
                .unwrap_err()
                .category,
            ErrorCategory::ConfigError
        );
    }
}
#[tokio::test]
async fn remaining_services_decode_upstream_fields() {
    let (server, jw) = client().await;
    for (path_, body) in [
        (
            "/jwglxt/xsxxxggl/xsxxwh_cxCkDgxsxx.html",
            json!({"xh":"001","xm":"示例"}),
        ),
        (
            "/jwglxt/kwgl/kscx_cxXsksxxIndex.html",
            json!({"items":[{"kcmc":"算法","zwh":5}]}),
        ),
        (
            "/jwglxt/cjcx/cjcx_cxXsXmcjList.html",
            json!({"items":[{"xmblmc":"期末","xmcj":"90"}]}),
        ),
        (
            "/jwglxt/cdjy/cdjy_cxXqjc.html",
            json!({"lhList":[{"JXLDM":"13","JXLMC":"教学楼"}]}),
        ),
    ] {
        Mock::given(path(path_))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
    }
    assert_eq!(jw.profile().await.unwrap().student_id, "001");
    assert_eq!(jw.exams(2026, 2).await.unwrap()[0].seat, "5");
    assert_eq!(
        jw.grade_details(2026, 2, "x").await.unwrap()[0].name,
        "期末"
    );
    assert_eq!(jw.buildings(2026, 1, "1").await.unwrap()[0].id, "13");
}
#[tokio::test]
async fn grid_accepts_rows_alias_and_zero_total_page() {
    let (server, jw) = client().await;
    Mock::given(path("/jwglxt/cjcx/cjcx_cxDgXscj.html"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "totalPage": 1,
            "rows": [{"kcmc": "高数", "cj": "90", "xf": 4, "jd": 4.0}]
        })))
        .mount(&server)
        .await;
    Mock::given(path("/jwglxt/kwgl/kscx_cxXsksxxIndex.html"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "totalPage": 0,
            "items": []
        })))
        .mount(&server)
        .await;
    let grades = jw.grades(2026, 1).await.unwrap();
    assert_eq!(grades.courses.len(), 1);
    assert_eq!(grades.courses[0].title, "高数");
    assert!(jw.exams(2026, 1).await.unwrap().is_empty());
}
#[tokio::test]
async fn profile_falls_back_to_html_when_json_returns_null() {
    let (server, jw) = client().await;
    Mock::given(method("POST"))
        .and(path("/jwglxt/xsxxxggl/xsxxwh_cxCkDgxsxx.html"))
        .respond_with(ResponseTemplate::new(200).set_body_string("null"))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/jwglxt/xsxxxggl/xsgrxxwh_cxXsgrxx.html"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"
            <div class="form-group">
              <label class="col-sm-4 control-label"><span class="red">*</span>学号：</label>
              <div class="col-sm-8" id="col_xh"><p class="form-control-static">222026000000001</p></div>
            </div>
            <div class="form-group">
              <label class="col-sm-4 control-label">姓名：</label>
              <div class="col-sm-8" id="col_xm"><p class="form-control-static">张三</p></div>
            </div>
            <div class="form-group">
              <label class="col-sm-4 control-label">学院名称：</label>
              <div class="col-sm-8"><label class="control-label">计算机与信息科学学院</label></div>
            </div>
            <div class="form-group">
              <label class="col-sm-4 control-label">专业名称：</label>
              <div class="col-sm-8"><p class="form-control-static">软件工程</p></div>
            </div>
            <div class="form-group">
              <label class="col-sm-4 control-label">班级名称：</label>
              <div class="col-sm-8"><p class="form-control-static">软工1班</p></div>
            </div>
            <div class="form-group">
              <label class="col-sm-4 control-label">学籍状态：</label>
              <div class="col-sm-8"><p class="form-control-static">在籍</p></div>
            </div>
            "#,
        ))
        .expect(1)
        .mount(&server)
        .await;
    let profile = jw.profile().await.unwrap();
    assert_eq!(profile.student_id, "222026000000001");
    assert_eq!(profile.name, "张三");
    assert_eq!(profile.college, "计算机与信息科学学院");
    assert_eq!(profile.major, "软件工程");
    assert_eq!(profile.class_name, "软工1班");
    assert_eq!(profile.status, "在籍");
    assert_eq!(
        Profile::parse_html(r#"<p class="error_title">无功能权限</p>"#)
            .unwrap_err()
            .category,
        ErrorCategory::SchemaInvalid
    );
    assert_eq!(
        Profile::parse_html("<div>empty</div>")
            .unwrap_err()
            .category,
        ErrorCategory::SchemaInvalid
    );
}
#[tokio::test]
async fn schedule_parses_real_swu_week_and_session_range_variants() {
    let (server, jw) = client().await;
    Mock::given(method("POST"))
        .and(path("/jwglxt/kbcx/xskbcx_cxXsKb.html"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "kbList": [
                {"kcmc": "高数", "zcd": "第2-4周(单),6周-8周(双),", "xqj": "1", "jc": "第1-2节"},
                {"kcmc": "线代", "zcd": "3~5周;7周 9-10周", "xqj": "3", "jc": "3-4节(10:30-12:10)"}
            ]
        })))
        .mount(&server)
        .await;
    let schedule = jw.schedule(2026, 1).await.unwrap();
    assert_eq!(schedule.courses.len(), 2);
    assert_eq!(schedule.courses[0].weeks, [3, 6, 8]);
    assert_eq!(schedule.courses[0].sessions, [1, 2]);
    assert_eq!(schedule.courses[1].weeks, [3, 4, 5, 7, 9, 10]);
    assert_eq!(schedule.courses[1].sessions, [3, 4]);
    let (bad_server, bad_jw) = client().await;
    Mock::given(method("POST"))
        .and(path("/jwglxt/kbcx/xskbcx_cxXsKb.html"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "kbList": [{"kcmc": "高数", "zcd": "bad 1-2周", "xqj": "1", "jc": "1-2节"}]
        })))
        .mount(&bad_server)
        .await;
    assert_eq!(
        bad_jw.schedule(2026, 1).await.unwrap_err().category,
        ErrorCategory::SchemaInvalid
    );
}

#[test]
fn schedule_range_limits_stay_independent_across_rows() {
    let mut row = json!({"kcmc":"算法","xqj":"2","jc":"第23至24节","zcd":"第61～64周（双）"});
    let course = Course::parse(&row).unwrap();
    assert_eq!(course.sessions, [23, 24]);
    assert_eq!(course.weeks, [62, 64]);

    row["jc"] = json!("25节");
    assert_eq!(Course::parse(&row).unwrap_err().stage, "jw.parse.sessions");
    row["jc"] = json!("1-2节");
    row["zcd"] = json!("65周");
    assert_eq!(Course::parse(&row).unwrap_err().stage, "jw.parse.weeks");
    row["zcd"] = json!("25周");
    assert_eq!(Course::parse(&row).unwrap().weeks, [25]);
}

#[test]
fn gpa_is_absent_without_counted_credits() {
    assert_eq!(Credits::from_grades(&[]).total.weighted_gpa, None);
    let grade = Grade::parse(&json!({"kcmc":"课程","cj":"85","xf":0,"jd":3.5})).unwrap();
    assert_eq!(Credits::from_grades(&[grade]).total.weighted_gpa, None);
}
