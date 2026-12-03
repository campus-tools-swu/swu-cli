use super::{Coordinates, Result, error};
use reqwest::{Client, Url, header};
use serde_json::Value;
use std::{f64::consts::PI, time::Duration};
use swu_core::{CoordinateSource, ErrorCategory, SecretString};

const AMAP_GEOCODE_URL: &str = "https://restapi.amap.com/v3/geocode/geo";
const NOMINATIM_SEARCH_URL: &str = "https://nominatim.openstreetmap.org/search";
const USER_AGENT: &str = concat!("swu-cli/", env!("CARGO_PKG_VERSION"));
const MAX_GEOCODE_BODY_BYTES: usize = 1024 * 1024;

const GCJ_A: f64 = 6_378_245.0;
const GCJ_EE: f64 = 0.006_693_421_622_965_943;

const CN_DIGITS: [char; 10] = ['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CampusBounds {
    pub name: &'static str,
    pub district: &'static str,
    pub min_lat: f64,
    pub max_lat: f64,
    pub min_lon: f64,
    pub max_lon: f64,
    pub viewbox: &'static str,
}

impl CampusBounds {
    pub fn contains(&self, latitude: f64, longitude: f64) -> bool {
        latitude.is_finite()
            && longitude.is_finite()
            && (self.min_lat..=self.max_lat).contains(&latitude)
            && (self.min_lon..=self.max_lon).contains(&longitude)
    }
}

pub const BEIBEI_CAMPUS: CampusBounds = CampusBounds {
    name: "beibei",
    district: "北碚",
    min_lat: 29.78,
    max_lat: 29.86,
    min_lon: 106.38,
    max_lon: 106.47,
    viewbox: "106.38,29.86,106.47,29.78",
};

pub const RONGCHANG_CAMPUS: CampusBounds = CampusBounds {
    name: "rongchang",
    district: "荣昌",
    min_lat: 29.37,
    max_lat: 29.44,
    min_lon: 105.55,
    max_lon: 105.63,
    viewbox: "105.55,29.44,105.63,29.37",
};

fn transform_lat(x: f64, y: f64) -> f64 {
    let mut ret = -100.0 + 2.0 * x + 3.0 * y + 0.2 * y * y + 0.1 * x * y + 0.2 * x.abs().sqrt();
    ret += (20.0 * (6.0 * x * PI).sin() + 20.0 * (2.0 * x * PI).sin()) * 2.0 / 3.0;
    ret += (20.0 * (y * PI).sin() + 40.0 * (y / 3.0 * PI).sin()) * 2.0 / 3.0;
    ret += (160.0 * (y / 12.0 * PI).sin() + 320.0 * (y * PI / 30.0).sin()) * 2.0 / 3.0;
    ret
}

fn transform_lon(x: f64, y: f64) -> f64 {
    let mut ret = 300.0 + x + 2.0 * y + 0.1 * x * x + 0.1 * x * y + 0.1 * x.abs().sqrt();
    ret += (20.0 * (6.0 * x * PI).sin() + 20.0 * (2.0 * x * PI).sin()) * 2.0 / 3.0;
    ret += (20.0 * (x * PI).sin() + 40.0 * (x / 3.0 * PI).sin()) * 2.0 / 3.0;
    ret += (150.0 * (x / 12.0 * PI).sin() + 300.0 * (x / 30.0 * PI).sin()) * 2.0 / 3.0;
    ret
}

/// Convert WGS-84 coordinates (OSM) to GCJ-02 (Amap/DingTalk) and validate campus bounds.
pub fn wgs84_to_gcj02(latitude: f64, longitude: f64) -> Result<Coordinates> {
    if !latitude.is_finite()
        || !longitude.is_finite()
        || !(-90.0..=90.0).contains(&latitude)
        || !(-180.0..=180.0).contains(&longitude)
    {
        return Err(error(
            ErrorCategory::LocationOutOfArea,
            "location",
            "当前位置超出支持的校区范围",
            false,
        ));
    }
    let dlat = transform_lat(longitude - 105.0, latitude - 35.0);
    let dlon = transform_lon(longitude - 105.0, latitude - 35.0);
    let radlat = latitude / 180.0 * PI;
    let magic = radlat.sin();
    let magic = 1.0 - GCJ_EE * magic * magic;
    let sqrtmagic = magic.sqrt();
    let dlat = (dlat * 180.0) / ((GCJ_A * (1.0 - GCJ_EE)) / (magic * sqrtmagic) * PI);
    let dlon = (dlon * 180.0) / (GCJ_A / sqrtmagic * radlat.cos() * PI);
    Coordinates::new(latitude + dlat, longitude + dlon)
}

fn cn_digit(text: &str) -> Option<u32> {
    let mut chars = text.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    match ch {
        '零' => Some(0),
        '一' => Some(1),
        '二' => Some(2),
        '三' => Some(3),
        '四' => Some(4),
        '五' => Some(5),
        '六' => Some(6),
        '七' => Some(7),
        '八' => Some(8),
        '九' => Some(9),
        _ => None,
    }
}

fn int_to_chinese(number: u32) -> Option<String> {
    if number < 10 {
        return CN_DIGITS.get(number as usize).map(ToString::to_string);
    }
    if number == 10 {
        return Some("十".to_owned());
    }
    if number < 20 {
        let ones = CN_DIGITS.get((number % 10) as usize)?;
        return Some(format!("十{ones}"));
    }
    if number < 100 {
        let tens = CN_DIGITS.get((number / 10) as usize)?;
        let ones = number % 10;
        if ones == 0 {
            return Some(format!("{tens}十"));
        }
        let ones_ch = CN_DIGITS.get(ones as usize)?;
        return Some(format!("{tens}十{ones_ch}"));
    }
    None
}

fn chinese_to_int(text: &str) -> Option<u32> {
    if let Some(digit) = cn_digit(text) {
        return Some(digit);
    }
    if text == "十" {
        return Some(10);
    }
    let (tens_str, ones_str) = text.split_once('十')?;
    if ones_str.contains('十') {
        return None;
    }
    let tens = if tens_str.is_empty() {
        1
    } else {
        cn_digit(tens_str)?
    };
    let ones = if ones_str.is_empty() {
        0
    } else {
        cn_digit(ones_str)?
    };
    Some(tens * 10 + ones)
}

fn building_name(label: &str, bounds: CampusBounds) -> String {
    let compact: String = label.chars().filter(|c| !c.is_whitespace()).collect();
    let mut s = compact.as_str();

    if let Some(rest) = s.strip_prefix("重庆") {
        s = rest.strip_prefix('市').unwrap_or(rest);
    }
    if let Some(rest) = s.strip_prefix(bounds.district) {
        s = rest.strip_prefix('区').unwrap_or(rest);
    }
    if let Some(rest) = s.strip_prefix("天生街道") {
        s = rest;
    }
    if let Some(after_road) = s.strip_prefix("天生路") {
        let digit_len: usize = after_road
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .map(char::len_utf8)
            .sum();
        if digit_len > 0
            && let Some(after_num) = after_road.get(digit_len..)
            && let Some(rest) = after_num.strip_prefix('号')
        {
            s = rest;
        }
    }

    while let Some(rest) = s.strip_prefix("西南大学") {
        s = rest;
    }
    let after_open = s
        .strip_prefix('（')
        .or_else(|| s.strip_prefix('('))
        .unwrap_or(s);
    if let Some(after_district) = after_open.strip_prefix(bounds.district)
        && let Some(after_campus) = after_district.strip_prefix("校区")
    {
        s = after_campus
            .strip_prefix('）')
            .or_else(|| after_campus.strip_prefix(')'))
            .unwrap_or(after_campus);
    }

    s.to_owned()
}

fn is_cjk(c: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&c)
}

fn is_cn_numeral_char(c: char) -> bool {
    matches!(
        c,
        '零' | '一' | '二' | '三' | '四' | '五' | '六' | '七' | '八' | '九' | '十' | '百'
    )
}

fn parse_dorm_parts(candidate: &str) -> Option<(&str, &str, &str)> {
    let chars: Vec<(usize, char)> = candidate.char_indices().collect();
    for prefix_len in (1..=3).rev() {
        if chars.len() <= prefix_len + 1 {
            continue;
        }
        let Some(&(_, yuan_char)) = chars.get(prefix_len) else {
            continue;
        };
        if yuan_char != '园' {
            continue;
        }
        if !chars
            .get(..prefix_len)
            .is_some_and(|slice| slice.iter().all(|&(_, c)| is_cjk(c)))
        {
            continue;
        }
        let Some(&(rest_start, _)) = chars.get(prefix_len + 1) else {
            continue;
        };
        let yuan = candidate.get(..rest_start)?;
        let rest = candidate.get(rest_start..)?;
        let (num_token, suffix) = match rest.chars().next_back() {
            Some(last @ ('舍' | '栋' | '号' | '楼')) => {
                let split = rest.len().checked_sub(last.len_utf8())?;
                (rest.get(..split)?, rest.get(split..)?)
            }
            _ => (rest, ""),
        };
        if num_token.is_empty() {
            continue;
        }
        let valid_num = num_token.bytes().all(|b| b.is_ascii_digit())
            || num_token.chars().all(is_cn_numeral_char);
        if valid_num {
            return Some((yuan, num_token, suffix));
        }
    }
    None
}

fn push_unique(vec: &mut Vec<String>, item: String) {
    if !vec.contains(&item) {
        vec.push(item);
    }
}

/// Build prioritized geocoding queries, campus bounds, and exact dorm tokens.
pub fn build_dormitory_queries(building: &str) -> (Vec<String>, CampusBounds, Vec<String>) {
    let cleaned = building.trim();
    let bounds = if cleaned.contains("荣昌") {
        RONGCHANG_CAMPUS
    } else {
        BEIBEI_CAMPUS
    };
    let mut queries = Vec::new();
    let mut tokens = Vec::new();

    let dorm_candidate = building_name(cleaned, bounds);
    if let Some((yuan, num_token, suffix)) = parse_dorm_parts(&dorm_candidate) {
        let number = if num_token.bytes().all(|b| b.is_ascii_digit()) {
            if num_token.len() <= 2 {
                num_token.parse::<u32>().ok()
            } else {
                None
            }
        } else {
            chinese_to_int(num_token)
        };

        if let Some(n) = number.filter(|&n| n > 0 && n < 100)
            && let Some(cn) = int_to_chinese(n)
        {
            let cn_form = format!("{yuan}{cn}{suffix}");
            let ar_form = format!("{yuan}{n}{suffix}");
            push_unique(&mut queries, format!("{} {cn_form}", bounds.district));
            push_unique(&mut queries, format!("{} {ar_form}", bounds.district));
            push_unique(&mut tokens, cn_form);
            push_unique(&mut tokens, ar_form);
        } else {
            let raw_form = format!("{yuan}{num_token}{suffix}");
            push_unique(&mut queries, format!("{} {raw_form}", bounds.district));
            push_unique(&mut tokens, raw_form);
        }
    }

    if !cleaned.is_empty() {
        push_unique(&mut queries, cleaned.to_owned());
    }

    (queries, bounds, tokens)
}

fn env_non_empty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn validate_url(raw: &str) -> Result<Url> {
    let config = || {
        error(
            ErrorCategory::ConfigError,
            "geocoding",
            "地理编码连接参数无效",
            false,
        )
    };
    let url = Url::parse(raw).map_err(|_| config())?;
    let local = matches!(url.host_str(), Some("127.0.0.1" | "[::1]"));
    if !(url.scheme() == "https" || (url.scheme() == "http" && local))
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(config());
    }
    Ok(url)
}

fn parse_coord_str(raw: &str, min: f64, max: f64) -> Option<f64> {
    let value = raw.trim().parse::<f64>().ok()?;
    (value.is_finite() && (min..=max).contains(&value)).then_some(value)
}

fn parse_coord_value(value: Option<&Value>, min: f64, max: f64) -> Option<f64> {
    let value = value?;
    let parsed = if let Some(n) = value.as_f64() {
        n
    } else {
        value.as_str()?.trim().parse::<f64>().ok()?
    };
    (parsed.is_finite() && (min..=max).contains(&parsed)).then_some(parsed)
}

#[derive(Debug)]
struct GeocoderInner {
    http: Client,
    amap_url: Url,
    nominatim_url: Url,
    amap_key: Option<SecretString>,
}

#[derive(Debug)]
pub struct Geocoder {
    inner: Option<GeocoderInner>,
}

impl Geocoder {
    pub fn from_env(timeout: Duration) -> Self {
        let amap_key = env_non_empty("SWU_AMAP_KEY").or_else(|| env_non_empty("SWUDK_AMAP_KEY"));
        Self::with_urls(AMAP_GEOCODE_URL, NOMINATIM_SEARCH_URL, amap_key, timeout)
            .unwrap_or(Self { inner: None })
    }

    pub fn with_urls(
        amap_url: &str,
        nominatim_url: &str,
        amap_key: Option<String>,
        timeout: Duration,
    ) -> Result<Self> {
        let config = || {
            error(
                ErrorCategory::ConfigError,
                "geocoding",
                "地理编码连接参数无效",
                false,
            )
        };
        if timeout.is_zero() {
            return Err(config());
        }
        let amap_url = validate_url(amap_url)?;
        let nominatim_url = validate_url(nominatim_url)?;
        let amap_key = amap_key
            .map(|k| k.trim().to_owned())
            .filter(|k| !k.is_empty())
            .map(SecretString::new);
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(timeout)
            .build()
            .map_err(|_| config())?;
        Ok(Self {
            inner: Some(GeocoderInner {
                http,
                amap_url,
                nominatim_url,
                amap_key,
            }),
        })
    }

    pub async fn resolve(&self, building: &str) -> Option<(Coordinates, CoordinateSource)> {
        let inner = self.inner.as_ref()?;
        let cleaned = building.trim();
        if cleaned.is_empty() {
            return None;
        }
        let (queries, bounds, tokens) = build_dormitory_queries(cleaned);
        if tokens.is_empty() {
            return None;
        }
        if let Some(amap_key) = inner.amap_key.as_ref()
            && let Some(coords) = inner
                .resolve_via_amap(cleaned, bounds, amap_key.expose_secret(), &tokens)
                .await
        {
            return Some((coords, CoordinateSource::Amap));
        }
        inner
            .resolve_via_nominatim(&queries, bounds, &tokens)
            .await
            .map(|coords| (coords, CoordinateSource::Osm))
    }
}

impl GeocoderInner {
    async fn fetch_json(&self, req: reqwest::RequestBuilder) -> Option<Value> {
        let mut response = req.send().await.ok()?;
        let status = response.status();
        if status.is_redirection() || !status.is_success() {
            return None;
        }
        if response
            .content_length()
            .is_some_and(|len| len > MAX_GEOCODE_BODY_BYTES as u64)
        {
            return None;
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if bytes.len().saturating_add(chunk.len()) > MAX_GEOCODE_BODY_BYTES {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).ok()
    }

    async fn resolve_via_amap(
        &self,
        building: &str,
        bounds: CampusBounds,
        api_key: &str,
        tokens: &[String],
    ) -> Option<Coordinates> {
        let req = self.http.get(self.amap_url.clone()).query(&[
            ("key", api_key),
            ("address", building),
            ("city", "重庆"),
        ]);
        let payload = self.fetch_json(req).await?;
        let obj = payload.as_object()?;
        if obj.get("status").and_then(Value::as_str) != Some("1") {
            return None;
        }
        let geocodes = obj.get("geocodes").and_then(Value::as_array)?;
        if geocodes.is_empty() {
            return None;
        }
        let expected_district = format!("{}区", bounds.district);
        let mut matches: Vec<Coordinates> = Vec::new();
        for item in geocodes {
            let Some(item) = item.as_object() else {
                continue;
            };
            if !matches!(
                item.get("level").and_then(Value::as_str),
                Some("兴趣点" | "门牌号")
            ) {
                continue;
            }
            if item.get("district").and_then(Value::as_str) != Some(expected_district.as_str()) {
                continue;
            }
            let Some(label) = item.get("formatted_address").and_then(Value::as_str) else {
                continue;
            };
            let normalized = building_name(label, bounds);
            if !tokens.iter().any(|token| token == &normalized) {
                continue;
            }
            let Some(location) = item.get("location").and_then(Value::as_str) else {
                continue;
            };
            let Some((lon_str, lat_str)) = location.split_once(',') else {
                continue;
            };
            let Some(lon) = parse_coord_str(lon_str, -180.0, 180.0) else {
                continue;
            };
            let Some(lat) = parse_coord_str(lat_str, -90.0, 90.0) else {
                continue;
            };
            if !bounds.contains(lat, lon) {
                continue;
            }
            let Ok(coords) = Coordinates::new(lat, lon) else {
                continue;
            };
            if !matches.contains(&coords) {
                matches.push(coords);
            }
        }
        if matches.len() == 1 {
            matches.first().copied()
        } else {
            None
        }
    }

    async fn resolve_via_nominatim(
        &self,
        queries: &[String],
        bounds: CampusBounds,
        tokens: &[String],
    ) -> Option<Coordinates> {
        for query in queries {
            let req = self
                .http
                .get(self.nominatim_url.clone())
                .header(header::USER_AGENT, USER_AGENT)
                .query(&[
                    ("q", query.as_str()),
                    ("format", "jsonv2"),
                    ("limit", "5"),
                    ("countrycodes", "cn"),
                    ("viewbox", bounds.viewbox),
                    ("bounded", "1"),
                ]);
            let Some(payload) = self.fetch_json(req).await else {
                continue;
            };
            let Some(items) = payload.as_array() else {
                continue;
            };
            if let Some((lat, lon)) = select_nominatim_candidate(items, bounds, tokens)
                && let Ok(converted) = wgs84_to_gcj02(lat, lon)
                && bounds.contains(converted.latitude(), converted.longitude())
            {
                return Some(converted);
            }
        }
        None
    }
}

fn select_nominatim_candidate(
    items: &[Value],
    bounds: CampusBounds,
    tokens: &[String],
) -> Option<(f64, f64)> {
    let other = if bounds == RONGCHANG_CAMPUS {
        BEIBEI_CAMPUS
    } else {
        RONGCHANG_CAMPUS
    };
    let mut matches: Vec<(f64, f64)> = Vec::new();
    for raw_item in items {
        let Some(item) = raw_item.as_object() else {
            continue;
        };
        let category = item.get("category").and_then(Value::as_str);
        let kind = item.get("type").and_then(Value::as_str);
        if category != Some("building")
            && !(category == Some("amenity") && kind == Some("student_accommodation"))
        {
            continue;
        }
        let display = item.get("display_name").and_then(Value::as_str);
        if display.is_some_and(|d| d.contains(other.district)) {
            continue;
        }
        let label = match item.get("name") {
            Some(Value::String(s)) if !s.is_empty() => s.as_str(),
            None | Some(Value::Null) | Some(Value::String(_)) => {
                display.and_then(|d| d.split(',').next()).unwrap_or("")
            }
            Some(_) => continue,
        };
        let normalized = building_name(label, bounds);
        if !tokens.iter().any(|token| token == &normalized) {
            continue;
        }
        let Some(lat) = parse_coord_value(item.get("lat"), -90.0, 90.0) else {
            continue;
        };
        let Some(lon) = parse_coord_value(item.get("lon"), -180.0, 180.0) else {
            continue;
        };
        if bounds.contains(lat, lon) && !matches.iter().any(|&(a, b)| a == lat && b == lon) {
            matches.push((lat, lon));
        }
    }
    if matches.len() == 1 {
        matches.first().copied()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{header, method, path, query_param},
    };

    #[test]
    fn wgs84_to_gcj02_converts_campus_points_and_rejects_invalid_inputs() {
        // Exact parity vectors against swu-checkin/geocoding.py.
        let beibei = wgs84_to_gcj02(29.8210, 106.4240).unwrap();
        assert!(BEIBEI_CAMPUS.contains(beibei.latitude(), beibei.longitude()));
        assert!((beibei.latitude() - 29.818_514_700_007_075).abs() < 1e-12);
        assert!((beibei.longitude() - 106.428_032_130_371_45).abs() < 1e-12);

        let rongchang = wgs84_to_gcj02(29.4050, 105.5900).unwrap();
        assert!(RONGCHANG_CAMPUS.contains(rongchang.latitude(), rongchang.longitude()));
        assert!((rongchang.latitude() - 29.402_020_986_161_187).abs() < 1e-12);
        assert!((rongchang.longitude() - 105.593_346_383_710_38).abs() < 1e-12);

        for (lat, lon) in [
            (f64::NAN, 106.42),
            (29.82, f64::INFINITY),
            (95.0, 106.42),
            (29.82, 181.0),
            (39.9042, 116.4074),
        ] {
            assert!(wgs84_to_gcj02(lat, lon).is_err());
        }
    }

    #[test]
    fn chinese_numeral_roundtrip_and_invalid_forms() {
        for n in 1..100 {
            let cn = int_to_chinese(n).unwrap();
            assert_eq!(
                chinese_to_int(&cn),
                Some(n),
                "failed roundtrip for {n} ({cn})"
            );
        }
        assert_eq!(int_to_chinese(10).as_deref(), Some("十"));
        assert_eq!(int_to_chinese(11).as_deref(), Some("十一"));
        assert_eq!(int_to_chinese(20).as_deref(), Some("二十"));
        assert_eq!(int_to_chinese(99).as_deref(), Some("九十九"));
        assert_eq!(int_to_chinese(100), None);
        assert_eq!(chinese_to_int("十十"), None);
        assert_eq!(chinese_to_int("一百"), None);
        assert_eq!(chinese_to_int("二三"), None);
        assert_eq!(chinese_to_int(""), None);
    }

    #[test]
    fn building_normalization_and_query_generation_for_both_campuses() {
        assert_eq!(
            building_name(
                "重庆市 北碚区 天生路2号 西南大学（北碚校区）橘园三舍",
                BEIBEI_CAMPUS
            ),
            "橘园三舍"
        );
        assert_eq!(
            building_name("重庆北碚西南大学(北碚校区)竹园12栋", BEIBEI_CAMPUS),
            "竹园12栋"
        );
        assert_eq!(
            building_name("西南大学(荣昌校区)桃园2舍", RONGCHANG_CAMPUS),
            "桃园2舍"
        );
        assert_eq!(
            building_name(
                "重庆市北碚区天生街道西南大学西南大学(北碚校区)梅园3舍",
                BEIBEI_CAMPUS
            ),
            "梅园3舍"
        );
        let (_, _, live_tokens) =
            build_dormitory_queries("重庆市北碚区天生街道西南大学西南大学(北碚校区)梅园3舍");
        assert_eq!(live_tokens, vec!["梅园三舍", "梅园3舍"]);

        let (queries, bounds, tokens) =
            build_dormitory_queries("重庆市北碚区天生路2号西南大学橘园3舍");
        assert_eq!(bounds, BEIBEI_CAMPUS);
        assert_eq!(tokens, vec!["橘园三舍", "橘园3舍"]);
        assert_eq!(
            queries,
            vec![
                "北碚 橘园三舍",
                "北碚 橘园3舍",
                "重庆市北碚区天生路2号西南大学橘园3舍",
            ]
        );

        let (rc_queries, rc_bounds, rc_tokens) =
            build_dormitory_queries("西南大学（荣昌校区）桃园十二栋");
        assert_eq!(rc_bounds, RONGCHANG_CAMPUS);
        assert_eq!(rc_tokens, vec!["桃园十二栋", "桃园12栋"]);
        assert_eq!(
            rc_queries,
            vec![
                "荣昌 桃园十二栋",
                "荣昌 桃园12栋",
                "西南大学（荣昌校区）桃园十二栋",
            ]
        );

        // Numbers >= 100 keep raw token without Chinese/Arabic expansion.
        let (_, _, raw_tokens) = build_dormitory_queries("橘园100号");
        assert_eq!(raw_tokens, vec!["橘园100号"]);

        // Non-dormitory building yields no tokens.
        let (_, _, none_tokens) = build_dormitory_queries("第三教学楼");
        assert!(none_tokens.is_empty());
    }

    #[test]
    fn with_urls_enforces_https_except_loopback() {
        let timeout = Duration::from_secs(2);
        assert!(
            Geocoder::with_urls(
                "http://example.com/amap",
                "https://nominatim.openstreetmap.org/search",
                None,
                timeout,
            )
            .is_err()
        );
        assert!(
            Geocoder::with_urls(
                "https://restapi.amap.com/v3/geocode/geo",
                "http://example.com/search",
                None,
                timeout,
            )
            .is_err()
        );
        assert!(
            Geocoder::with_urls(
                "http://127.0.0.1:8080/geo?x=1",
                "http://127.0.0.1:8080/search",
                None,
                timeout,
            )
            .is_err()
        );
        assert!(
            Geocoder::with_urls(
                "http://127.0.0.1:8080/geo",
                "http://[::1]:8080/search",
                None,
                Duration::ZERO,
            )
            .is_err()
        );
        assert!(
            Geocoder::with_urls(
                "http://127.0.0.1:8080/geo",
                "http://[::1]:8080/search",
                Some("k".into()),
                timeout,
            )
            .is_ok()
        );
    }

    #[tokio::test]
    async fn amap_success_and_rejections() {
        // 1. Valid Amap match returns CoordinateSource::Amap without hitting Nominatim.
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/amap"))
            .and(query_param("key", "fixture-amap-key"))
            .and(query_param("address", "橘园3舍"))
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
            .mount(&server)
            .await;

        let geocoder = Geocoder::with_urls(
            &format!("{}/amap", server.uri()),
            &format!("{}/nominatim", server.uri()),
            Some("fixture-amap-key".into()),
            Duration::from_secs(2),
        )
        .unwrap();
        let (coords, source) = geocoder.resolve("橘园3舍").await.unwrap();
        assert_eq!(source, CoordinateSource::Amap);
        assert_eq!(coords, Coordinates::new(29.8200, 106.4250).unwrap());

        // 2. Out-of-bounds, ambiguous, and 3xx redirect responses are all rejected.
        for response in [
            ResponseTemplate::new(200).set_body_json(json!({
                "status": "1",
                "geocodes": [{
                    "level": "兴趣点",
                    "district": "北碚区",
                    "formatted_address": "重庆市北碚区橘园三舍",
                    "location": "106.9000,29.9900"
                }]
            })),
            ResponseTemplate::new(200).set_body_json(json!({
                "status": "1",
                "geocodes": [
                    {
                        "level": "兴趣点",
                        "district": "北碚区",
                        "formatted_address": "重庆市北碚区橘园三舍",
                        "location": "106.4250,29.8200"
                    },
                    {
                        "level": "门牌号",
                        "district": "北碚区",
                        "formatted_address": "重庆市北碚区橘园3舍",
                        "location": "106.4260,29.8210"
                    }
                ]
            })),
            ResponseTemplate::new(302).insert_header("location", "/redirected"),
        ] {
            let s = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/amap"))
                .respond_with(response)
                .expect(1)
                .mount(&s)
                .await;
            Mock::given(method("GET"))
                .and(path("/nominatim"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
                .mount(&s)
                .await;
            let g = Geocoder::with_urls(
                &format!("{}/amap", s.uri()),
                &format!("{}/nominatim", s.uri()),
                Some("k".into()),
                Duration::from_secs(2),
            )
            .unwrap();
            assert!(g.resolve("橘园3舍").await.is_none());
            // Verify redirect target was never requested.
            let reqs = s.received_requests().await.unwrap();
            assert!(reqs.iter().all(|r| r.url.path() != "/redirected"));
        }
    }

    #[tokio::test]
    async fn nominatim_fallback_converts_wgs84_and_rejects_cross_campus() {
        let server = MockServer::start().await;
        // Amap returns 302 (rejected) -> falls back to Nominatim.
        Mock::given(method("GET"))
            .and(path("/amap"))
            .respond_with(ResponseTemplate::new(302).insert_header("location", "/evil"))
            .expect(1)
            .mount(&server)
            .await;
        // First query returns a cross-campus (荣昌) candidate that must be rejected + non-building item.
        Mock::given(method("GET"))
            .and(path("/nominatim"))
            .and(header("user-agent", "swu-cli/0.1.0"))
            .and(query_param("q", "北碚 橘园三舍"))
            .and(query_param("format", "jsonv2"))
            .and(query_param("limit", "5"))
            .and(query_param("countrycodes", "cn"))
            .and(query_param("viewbox", BEIBEI_CAMPUS.viewbox))
            .and(query_param("bounded", "1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {
                    "category": "building",
                    "type": "dormitory",
                    "name": "橘园三舍",
                    "display_name": "橘园三舍, 荣昌区, 重庆市",
                    "lat": "29.8210",
                    "lon": "106.4240"
                },
                {
                    "category": "highway",
                    "type": "residential",
                    "name": "橘园三舍",
                    "display_name": "橘园三舍, 北碚区, 重庆市",
                    "lat": "29.8210",
                    "lon": "106.4240"
                }
            ])))
            .expect(1)
            .mount(&server)
            .await;
        // Second query returns valid student_accommodation in Beibei with empty name (uses display_name).
        Mock::given(method("GET"))
            .and(path("/nominatim"))
            .and(header("user-agent", "swu-cli/0.1.0"))
            .and(query_param("q", "北碚 橘园3舍"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {
                    "category": "amenity",
                    "type": "student_accommodation",
                    "name": "",
                    "display_name": "西南大学橘园3舍, 北碚区, 重庆市, 中国",
                    "lat": "29.8210",
                    "lon": "106.4240"
                }
            ])))
            .expect(1)
            .mount(&server)
            .await;

        let geocoder = Geocoder::with_urls(
            &format!("{}/amap", server.uri()),
            &format!("{}/nominatim", server.uri()),
            Some("k".into()),
            Duration::from_secs(2),
        )
        .unwrap();
        let (coords, source) = geocoder.resolve("橘园3舍").await.unwrap();
        assert_eq!(source, CoordinateSource::Osm);
        let expected = wgs84_to_gcj02(29.8210, 106.4240).unwrap();
        assert_eq!(coords, expected);
        assert!(
            server
                .received_requests()
                .await
                .unwrap()
                .iter()
                .all(|r| r.url.path() != "/evil")
        );
    }

    #[tokio::test]
    async fn oversized_body_is_rejected() {
        let server = MockServer::start().await;
        let big = " ".repeat(MAX_GEOCODE_BODY_BYTES + 16);
        Mock::given(method("GET"))
            .and(path("/nominatim"))
            .respond_with(ResponseTemplate::new(200).set_body_string(big))
            .mount(&server)
            .await;
        let geocoder = Geocoder::with_urls(
            &format!("{}/amap", server.uri()),
            &format!("{}/nominatim", server.uri()),
            None,
            Duration::from_secs(2),
        )
        .unwrap();
        assert!(geocoder.resolve("橘园3舍").await.is_none());
    }

    #[tokio::test]
    async fn amap_filters_status_level_district_and_deduplicates_identical_coords() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/amap"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "1",
                "geocodes": [
                    {
                        "level": "区县",
                        "district": "北碚区",
                        "formatted_address": "重庆市北碚区橘园三舍",
                        "location": "106.4250,29.8200"
                    },
                    {
                        "level": "兴趣点",
                        "district": "荣昌区",
                        "formatted_address": "重庆市北碚区橘园三舍",
                        "location": "106.4250,29.8200"
                    },
                    {
                        "level": "门牌号",
                        "district": "北碚区",
                        "formatted_address": "重庆市北碚区橘园三舍",
                        "location": "106.4250,29.8200"
                    },
                    {
                        "level": "兴趣点",
                        "district": "北碚区",
                        "formatted_address": "重庆市北碚区西南大学橘园3舍",
                        "location": "106.4250,29.8200"
                    }
                ]
            })))
            .expect(1)
            .mount(&server)
            .await;

        let geocoder = Geocoder::with_urls(
            &format!("{}/amap", server.uri()),
            &format!("{}/nominatim", server.uri()),
            Some("AMAP_SECRET_CANARY".into()),
            Duration::from_secs(2),
        )
        .unwrap();
        assert!(!format!("{geocoder:?}").contains("AMAP_SECRET_CANARY"));
        let (coords, source) = geocoder.resolve("橘园3舍").await.unwrap();
        assert_eq!(source, CoordinateSource::Amap);
        assert_eq!(coords, Coordinates::new(29.8200, 106.4250).unwrap());

        // status != "1" fails closed.
        let s2 = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/amap"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "0",
                "geocodes": [{
                    "level": "兴趣点",
                    "district": "北碚区",
                    "formatted_address": "重庆市北碚区橘园三舍",
                    "location": "106.4250,29.8200"
                }]
            })))
            .expect(1)
            .mount(&s2)
            .await;
        Mock::given(method("GET"))
            .and(path("/nominatim"))
            .respond_with(ResponseTemplate::new(301).insert_header("location", "/never"))
            .mount(&s2)
            .await;
        let g2 = Geocoder::with_urls(
            &format!("{}/amap", s2.uri()),
            &format!("{}/nominatim", s2.uri()),
            Some("k".into()),
            Duration::from_secs(2),
        )
        .unwrap();
        assert!(g2.resolve("橘园3舍").await.is_none());
        assert!(
            s2.received_requests()
                .await
                .unwrap()
                .iter()
                .all(|r| r.url.path() != "/never")
        );

        // Zero-timeout from_env fails closed without panicking.
        assert!(
            Geocoder::from_env(Duration::ZERO)
                .resolve("橘园3舍")
                .await
                .is_none()
        );
    }
}
