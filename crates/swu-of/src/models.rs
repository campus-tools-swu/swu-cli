use super::{Result, error, schema};
use jiff::civil::DateTime;
use serde::Serialize;
use serde_json::Value;
use swu_core::{ErrorCategory, now_shanghai};

pub(crate) fn text_at<'a>(v: &'a Value, path: &str, stage: &'static str) -> Result<&'a str> {
    v.pointer(path)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.trim() == *s)
        .ok_or_else(|| schema(stage))
}

#[derive(Debug, Serialize)]
pub struct StudentProfile {
    pub student_id: String,
}
#[derive(Debug, Serialize)]
pub struct DormitoryInfo {
    pub building: String,
    pub room: String,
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
        Ok(Self {
            building: field("qsqddd")?,
            room: field("qdbj")?,
        })
    }
}

/// Current coordinates supplied by the caller in the map coordinate system used by OF.
#[derive(Clone, Copy, Serialize)]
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
            "审核中" | "未同意" | "已拒绝" | "已撤销" | "已驳回" => Ok(Self {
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
