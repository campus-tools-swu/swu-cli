use super::{Result, error, schema};
use jiff::civil::DateTime;
use serde::Serialize;
use serde_json::{Value, json};
use swu_core::{ErrorCategory, now_shanghai};

pub(crate) fn text_at<'a>(v: &'a Value, path: &str, stage: &'static str) -> Result<&'a str> {
    v.pointer(path)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.trim() == *s)
        .ok_or_else(|| schema(stage))
}

fn parse_coord_number(value: &Value) -> Option<f64> {
    if let Some(n) = value.as_f64() {
        return n.is_finite().then_some(n);
    }
    value
        .as_str()
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|n| n.is_finite())
}

#[derive(Debug, Serialize)]
pub struct StudentProfile {
    pub student_id: String,
}
#[derive(Debug, Serialize)]
pub struct DormitoryInfo {
    pub building: String,
    pub room: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coordinates: Option<Coordinates>,
}
impl DormitoryInfo {
    pub(crate) fn parse(v: &Value) -> Result<Self> {
        let columns = v
            .pointer("/data/columnList")
            .and_then(Value::as_array)
            .ok_or_else(|| schema("dorm"))?;
        let field = |key: &str| -> Result<String> {
            let mut items = columns.iter().filter(|c| c["prop"].as_str() == Some(key));
            let item = items.next().ok_or_else(|| schema("dorm"))?;
            if items.next().is_some() {
                return Err(schema("dorm"));
            }
            Ok(text_at(item, "/value", "dorm")?.to_owned())
        };
        let location_candidates: Vec<&Value> = columns
            .iter()
            .filter(|c| {
                c.get("prop").and_then(Value::as_str) == Some("qddz")
                    || (c.get("prop").is_none()
                        && c.get("address").is_some()
                        && c.get("latitude").is_some()
                        && c.get("longitude").is_some()
                        && c.get("qdbj").is_some())
            })
            .collect();
        if location_candidates.len() > 1 {
            return Err(schema("dorm"));
        }
        let coordinates = location_candidates.first().and_then(|loc| {
            let lat = loc.get("latitude").and_then(parse_coord_number)?;
            let lon = loc.get("longitude").and_then(parse_coord_number)?;
            Coordinates::new(lat, lon).ok()
        });
        Ok(Self {
            building: field("qsqddd")?,
            room: field("qdbj")?,
            coordinates,
        })
    }
}

/// Coordinates in the GCJ-02 map coordinate system used by OF (Beibei or Rongchang campus).
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Coordinates {
    latitude: f64,
    longitude: f64,
}
impl Coordinates {
    pub fn new(latitude: f64, longitude: f64) -> Result<Self> {
        let in_bounds = |(south, north, west, east)| {
            (south..=north).contains(&latitude) && (west..=east).contains(&longitude)
        };
        if in_bounds((29.78, 29.86, 106.38, 106.47)) || in_bounds((29.37, 29.44, 105.55, 105.63)) {
            Ok(Self {
                latitude,
                longitude,
            })
        } else {
            Err(error(
                ErrorCategory::LocationOutOfArea,
                "location",
                "当前位置超出支持的校区范围",
                false,
            ))
        }
    }
    pub fn latitude(&self) -> f64 {
        self.latitude
    }
    pub fn longitude(&self) -> f64 {
        self.longitude
    }
    pub fn district_ad_code(&self) -> &'static str {
        if (29.37..=29.44).contains(&self.latitude) && (105.55..=105.63).contains(&self.longitude) {
            "500153"
        } else {
            "500109"
        }
    }
    pub(crate) fn verify_map_data(&self, address: &str, time_ms: i64) -> Value {
        json!({
            "errorCode": 0,
            "errorMessage": "",
            "locationType": 5,
            "accuracy": 30,
            "latitude": self.latitude,
            "longitude": self.longitude,
            "province": "",
            "city": "",
            "district": "",
            "road": "",
            "address": address,
            "netType": "wifi",
            "operatorType": "unknown",
            "imei": "imei",
            "time": time_ms,
            "provider": "lbs",
            "isFromMock": false,
            "isGpsEnabled": true,
            "isWifiEnabled": true,
            "isMobileEnabled": true,
            "isOffset": true,
            "cityAdCode": "023",
            "districtAdCode": self.district_ad_code(),
        })
    }
    pub(crate) fn submit_qddz(&self, address: &str, time_ms: i64) -> Value {
        json!({
            "latitude": self.latitude,
            "longitude": self.longitude,
            "address": address,
            "netType": "wifi",
            "operatorType": "unknown",
            "imei": "imei",
            "time": time_ms,
            "provider": "lbs",
            "isFromMock": false,
            "isGpsEnabled": true,
            "isWifiEnabled": true,
            "isMobileEnabled": false,
            "isOffset": true,
            "cityAdCode": "023",
            "districtAdCode": self.district_ad_code(),
            "isArea": true,
            "tip": "当前在签到范围内",
        })
    }
}

#[derive(Debug, Serialize)]
pub struct Transition {
    pub record_id: Option<Value>,
    pub form_id: Option<Value>,
    pub checkin_status: String,
}
impl Transition {
    pub(crate) fn parse(v: &Value) -> Result<Self> {
        let id = |field: &str| -> Result<Option<Value>> {
            let Some(value) = v.get(field) else {
                return Ok(None);
            };
            if value
                .as_str()
                .is_some_and(|s| !s.trim().is_empty() && s.trim() == s)
                || value.is_u64()
            {
                Ok(Some(value.clone()))
            } else {
                Err(schema("transition"))
            }
        };
        let checkin_status = text_at(v, "/qdzt", "transition")?;
        if !matches!(checkin_status, "已签到" | "未签到") {
            return Err(schema("transition"));
        }
        let result = Self {
            record_id: id("id")?,
            form_id: id("formId")?,
            checkin_status: checkin_status.into(),
        };
        if !result.checked() && (result.record_id.is_none() || result.form_id.is_none()) {
            return Err(schema("transition"));
        }
        Ok(result)
    }
    pub fn checked(&self) -> bool {
        self.checkin_status == "已签到"
    }
}

#[derive(Debug, Serialize)]
pub struct VerifyResult {
    pub is_area: bool,
    pub tip_sanitized_code: &'static str,
}
#[derive(Debug, Serialize)]
pub struct LeaveRecord {
    pub status: String,
    pub start: Option<String>,
    pub end: Option<String>,
    #[serde(skip)]
    interval: Option<(DateTime, DateTime)>,
}
impl LeaveRecord {
    pub(crate) fn parse(v: &Value) -> Result<Self> {
        let status = text_at(v, "/lcztmc", "leave")?;
        match status {
            "已同意" => {
                let start = text_at(v, "/kssj", "leave")?;
                let end = text_at(v, "/jssj", "leave")?;
                let parse = |s: &str| {
                    DateTime::strptime("%Y-%m-%d %H:%M", s)
                        .or_else(|_| DateTime::strptime("%Y-%m-%d %H:%M:%S", s))
                        .map_err(|_| schema("leave"))
                };
                let interval = (parse(start)?, parse(end)?);
                if interval.0 > interval.1 {
                    return Err(schema("leave"));
                }
                Ok(Self {
                    status: status.into(),
                    start: Some(start.into()),
                    end: Some(end.into()),
                    interval: Some(interval),
                })
            }
            "审核中" | "审批中" | "未同意" | "已拒绝" | "已撤销" | "已驳回" | "已取消"
            | "已销假" | "草稿" => Ok(Self {
                status: status.into(),
                start: None,
                end: None,
                interval: None,
            }),
            _ => Err(schema("leave")),
        }
    }
    pub fn active(&self) -> bool {
        let now = now_shanghai().datetime();
        self.interval.is_some_and(|(a, b)| a <= now && now <= b)
    }
}
