use encoding_rs::{Encoding, GB18030};
use regex::Regex;
use reqwest::{Client, Method, redirect::Policy};
use scraper::{ElementRef, Html, Selector};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};
use swu_core::{DormAddressProvider, ErrorCategory, SwuError};
use url::Url;

pub const DEFAULT_BASE: &str = "http://211.83.23.198";
pub type Result<T> = std::result::Result<T, SwuError>;
fn config() -> SwuError {
    SwuError::new(
        ErrorCategory::ConfigError,
        "utility.config",
        "水电查询参数无效",
        false,
    )
}
fn schema() -> SwuError {
    SwuError::new(
        ErrorCategory::SchemaInvalid,
        "utility.parse",
        "宿舍水电页面格式异常",
        false,
    )
}
fn campus() -> SwuError {
    SwuError::new(
        ErrorCategory::CampusNetworkRequired,
        "utility.connect",
        "请连接校园网或学校 VPN 后重试",
        true,
    )
}
fn network() -> SwuError {
    SwuError::new(
        ErrorCategory::NetworkError,
        "utility.request",
        "宿舍水电请求失败",
        true,
    )
}
fn selector(s: &str) -> Result<Selector> {
    Selector::parse(s).map_err(|_| schema())
}
fn cell_text(node: ElementRef<'_>) -> String {
    node.text().collect::<String>().trim().to_owned()
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct BuildingOption {
    pub id: String,
    pub name: String,
}
#[derive(Debug, Serialize)]
pub struct MatchError {
    pub candidates: Vec<BuildingOption>,
}
pub fn resolve_building_id(
    name: &str,
    options: &[BuildingOption],
) -> std::result::Result<String, MatchError> {
    fn normal(name: &str) -> String {
        let numerals = [
            "二十", "十九", "十八", "十七", "十六", "十五", "十四", "十三", "十二", "十一", "十",
            "九", "八", "七", "六", "五", "四", "三", "二", "一",
        ];
        let mut name = name.trim().to_owned();
        for (i, n) in numerals.iter().enumerate() {
            name = name.replace(n, &(20 - i).to_string())
        }
        name.replace("宿舍", "")
            .replace("公寓", "")
            .replace("号楼", "")
            .chars()
            .filter(|c| !c.is_whitespace() && !matches!(c, '舍' | '栋' | '楼' | '园' | '号' | '-'))
            .collect()
    }
    let key = normal(name);
    let matched: Vec<_> = options
        .iter()
        .filter(|b| !key.is_empty() && normal(&b.name) == key)
        .cloned()
        .collect();
    match matched.as_slice() {
        [one] => Ok(one.id.clone()),
        [] => Err(MatchError {
            candidates: options.to_vec(),
        }),
        _ => Err(MatchError {
            candidates: matched,
        }),
    }
}
#[derive(Debug, Serialize)]
pub struct BasicInfo {
    pub fields: BTreeMap<String, String>,
    pub current_remaining_amount: Option<f64>,
}
pub type UtilityRow = BTreeMap<String, String>;
#[derive(Debug, Serialize)]
pub struct Records {
    pub records: Vec<UtilityRow>,
    pub pages_read: usize,
    pub total_pages: usize,
}
#[derive(Debug, Serialize)]
pub struct UtilityData {
    pub basic: BasicInfo,
    pub month_summary: Option<UtilityRow>,
    pub daily: Records,
    pub payments: Records,
}
pub struct UtilityClient {
    base: Url,
    timeout: Duration,
}
impl UtilityClient {
    pub fn new(base: &str, timeout: Duration) -> Result<Self> {
        let mut base = Url::parse(base).map_err(|_| config())?;
        if !matches!(base.scheme(), "http" | "https")
            || base.host().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(config());
        }
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()))
        }
        Ok(Self { base, timeout })
    }
    fn session(&self) -> Result<Client> {
        Client::builder()
            .cookie_store(true)
            .redirect(Policy::none())
            .timeout(self.timeout)
            .build()
            .map_err(|_| config())
    }
    async fn page(
        &self,
        http: &Client,
        path: &str,
        login: Option<&[(&str, &str)]>,
    ) -> Result<String> {
        let url = self.base.join(path).map_err(|_| config())?;
        for attempt in 0..3 {
            let mut req = http.request(
                if login.is_some() {
                    Method::POST
                } else {
                    Method::GET
                },
                url.clone(),
            );
            if let Some(fields) = login {
                req = req.form(fields)
            }
            let response = async {
                let res = req.send().await?;
                if res.status().as_u16() == 400 {
                    return Ok(Err(campus()));
                }
                if !res.status().is_success() {
                    return Ok(Err(network()));
                }
                let header = res
                    .headers()
                    .get("content-type")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_owned();
                let bytes = res.bytes().await?;
                Ok::<_, reqwest::Error>(decode(&bytes, &header))
            }
            .await;
            match response {
                Ok(parsed) => return parsed,
                Err(e) => {
                    let transient = e.is_timeout() || e.is_connect() || e.is_body();
                    if !transient || attempt == 2 {
                        return Err(if e.is_timeout() || e.is_connect() {
                            campus()
                        } else {
                            network()
                        });
                    }
                    tokio::time::sleep(Duration::from_millis(100 << attempt)).await;
                }
            }
        }
        Err(network())
    }
    pub async fn fetch_buildings(&self) -> Result<Vec<BuildingOption>> {
        parse_buildings(&self.page(&self.session()?, "", None).await?)
    }
    pub async fn query_auto(
        &self,
        provider: &dyn DormAddressProvider,
        max_pages: usize,
    ) -> Result<UtilityData> {
        let address = provider.get_dorm_address().await?;
        let id = resolve_building_id(&address.building, &self.fetch_buildings().await?).map_err(
            |_| {
                SwuError::new(
                    ErrorCategory::ConfigError,
                    "utility.building",
                    "宿舍楼无法唯一匹配，请手动选择",
                    false,
                )
            },
        )?;
        self.query_utility(&id, &address.room, max_pages).await
    }
    pub async fn query_utility(
        &self,
        building_id: &str,
        room_code: &str,
        max_pages: usize,
    ) -> Result<UtilityData> {
        if building_id.trim().is_empty()
            || !(1..=4).contains(&room_code.len())
            || !room_code.bytes().all(|b| b.is_ascii_digit())
            || max_pages == 0
        {
            return Err(config());
        }
        let room = format!("{room_code:0>4}");
        let http = self.session()?;
        self.page(&http, "", None).await?;
        self.page(
            &http,
            "account.do?command=login",
            Some(&[
                ("buildid", building_id),
                ("roomcode", &room),
                ("ckcode", ""),
            ]),
        )
        .await?;
        let basic = parse_basic(&self.page(&http, "basicmessage.do", None).await?)?;
        let (month_summary, daily) = self.records(&http, "balance.do", true, max_pages).await?;
        let (_, payments) = self.records(&http, "payment.do", false, max_pages).await?;
        Ok(UtilityData {
            basic,
            month_summary,
            daily,
            payments,
        })
    }
    async fn records(
        &self,
        http: &Client,
        path: &str,
        daily: bool,
        limit: usize,
    ) -> Result<(Option<UtilityRow>, Records)> {
        let first = self.page(http, path, None).await?;
        let (summary, mut records, total_pages) = parse_records(&first, daily)?;
        let pages_read = total_pages.min(limit).max(1);
        for n in 2..=pages_read {
            let text = self.page(http, &format!("{path}?page={n}"), None).await?;
            let (_, more, pages) = parse_records(&text, daily)?;
            if pages != total_pages {
                return Err(schema());
            }
            records.extend(more);
        }
        Ok((
            summary,
            Records {
                records,
                pages_read,
                total_pages,
            },
        ))
    }
}
fn decode(bytes: &[u8], header: &str) -> Result<String> {
    let charset = header
        .split(';')
        .skip(1)
        .filter_map(|s| s.split_once('='))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("charset"))
        .and_then(|(_, v)| Encoding::for_label(v.trim().trim_matches(['"', '\'']).as_bytes()));
    if charset.is_none()
        && let Ok(s) = std::str::from_utf8(bytes)
    {
        return Ok(s.to_owned());
    }
    let (text, _, bad) = charset.unwrap_or(GB18030).decode(bytes);
    if bad {
        Err(schema())
    } else {
        Ok(text.into_owned())
    }
}
fn parse_buildings(text: &str) -> Result<Vec<BuildingOption>> {
    let doc = Html::parse_document(text);
    let select = doc
        .select(&selector("select#buildid")?)
        .next()
        .ok_or_else(schema)?;
    let mut seen = BTreeSet::new();
    Ok(select
        .select(&selector("option")?)
        .filter_map(|o| {
            let id = o.attr("value")?.trim();
            let name = cell_text(o);
            (!id.is_empty()
                && !name.is_empty()
                && !name.contains("请选择")
                && seen.insert((id.to_owned(), name.clone())))
            .then(|| BuildingOption {
                id: id.to_owned(),
                name,
            })
        })
        .collect())
}
fn parse_basic(text: &str) -> Result<BasicInfo> {
    let doc = Html::parse_document(text);
    let table = doc
        .select(&selector("table.bor_roundtable.mrg_x10")?)
        .next()
        .ok_or_else(schema)?;
    let mut fields = BTreeMap::new();
    let cells = selector("td")?;
    for row in table.select(&selector("tr")?) {
        let values: Vec<_> = row.select(&cells).map(cell_text).collect();
        for pair in values.as_chunks::<2>().0 {
            let label = pair[0].trim_end_matches(['：', ':']).trim();
            if matches!(
                label,
                "上次缴费日期"
                    | "账户剩余金额"
                    | "电表表号"
                    | "水表表号"
                    | "计费电量"
                    | "计费水量"
                    | "电费"
                    | "水费"
                    | "电费费率"
                    | "水费费率"
                    | "可用电补助"
                    | "可用水补助"
                    | "目前剩余金额"
                    | "最后结算日期"
            ) {
                fields.insert(label.to_owned(), pair[1].clone());
            }
        }
    }
    if fields.is_empty() {
        return Err(schema());
    }
    let number = Regex::new(r"[+-]?\d+(?:\.\d+)?").map_err(|_| schema())?;
    let current_remaining_amount = fields
        .get("目前剩余金额")
        .and_then(|v| number.find(v))
        .and_then(|v| v.as_str().parse().ok());
    Ok(BasicInfo {
        fields,
        current_remaining_amount,
    })
}
fn table_rows(table: ElementRef<'_>) -> Result<Vec<UtilityRow>> {
    let row_selector = selector("tr")?;
    let mut rows = table.select(&row_selector);
    let cells = selector("th,td")?;
    let headers: Vec<_> = rows
        .next()
        .ok_or_else(schema)?
        .select(&cells)
        .map(cell_text)
        .collect();
    let mut output = Vec::new();
    for row in rows {
        let values: Vec<_> = row.select(&cells).map(cell_text).collect();
        if values.is_empty()
            || values.len() == 1
                && (values[0].is_empty()
                    || values[0].contains("暂无")
                    || values[0].contains("无记录"))
        {
            continue;
        }
        if headers.len() != values.len()
            || headers.iter().any(String::is_empty)
            || headers.iter().collect::<BTreeSet<_>>().len() != headers.len()
        {
            return Err(schema());
        }
        output.push(headers.iter().cloned().zip(values).collect());
    }
    Ok(output)
}
fn parse_records(text: &str, daily: bool) -> Result<(Option<UtilityRow>, Vec<UtilityRow>, usize)> {
    let doc = Html::parse_document(text);
    let mut summary = None;
    if daily
        && let Some(table) = doc
            .select(&selector("table.bor_roundtable.mrg_x30")?)
            .next()
    {
        summary = table_rows(table)?.into_iter().next()
    }
    let table = doc
        .select(&selector(if daily {
            "table.bor_roundtable:not(.mrg_x30)"
        } else {
            "table.bor_roundtable"
        })?)
        .next()
        .ok_or_else(schema)?;
    let pages =
        Regex::new(r"(?i)(?:共\s*(\d+)\s*页|lastpage\s*=\s*(\d+))").map_err(|_| schema())?;
    let count = pages
        .captures(text)
        .and_then(|c| c.get(1).or_else(|| c.get(2)))
        .map(|s| s.as_str().parse())
        .transpose()
        .map_err(|_| schema())?
        .unwrap_or(1);
    Ok((summary, table_rows(table)?, count))
}

#[cfg(test)]
mod tests;
