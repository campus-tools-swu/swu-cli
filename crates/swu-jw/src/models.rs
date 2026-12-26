use super::{Result, schema, schema_at};
use jiff::civil::Date;
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

pub(crate) fn field(row: &Value, keys: &[&str]) -> String {
    keys.iter()
        .find_map(|key| match &row[*key] {
            Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .unwrap_or_default()
}
fn required(row: &Value, keys: &[&str]) -> Result<String> {
    let value = field(row, keys);
    if value.is_empty() {
        Err(schema())
    } else {
        Ok(value)
    }
}

#[derive(Debug, Serialize)]
pub struct Profile {
    pub student_id: String,
    pub name: String,
    pub college: String,
    pub major: String,
    pub class_name: String,
    pub status: String,
}
impl Profile {
    pub(crate) fn parse(row: &Value) -> Result<Self> {
        Ok(Self {
            student_id: required(row, &["xh"])?,
            name: required(row, &["xm"])?,
            college: field(row, &["zsjg_id", "jg_id"]),
            major: field(row, &["zszyh_id", "zyh_id"]),
            class_name: field(row, &["bh_id"]),
            status: field(row, &["xjztdm"]),
        })
    }
    pub(crate) fn parse_html(html: &str) -> Result<Self> {
        if html.contains("无功能权限") {
            return Err(schema());
        }
        let tag_pat = Regex::new(r"<[^>]*>").map_err(|_| schema())?;
        let decode = |raw: &str| -> String {
            tag_pat
                .replace_all(raw, "")
                .replace("&nbsp;", " ")
                .replace('\u{a0}', " ")
                .replace("&amp;", "&")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&#39;", "'")
                .trim()
                .to_owned()
        };
        let mut by_col: BTreeMap<String, String> = BTreeMap::new();
        let col_pat = Regex::new(
            r#"(?is)id\s*=\s*["'](col_[a-z0-9_]+)["'][^>]*>\s*<(?:p|label)\b[^>]*>(.*?)</(?:p|label)>"#,
        )
        .map_err(|_| schema())?;
        for cap in col_pat.captures_iter(html) {
            let val = decode(&cap[2]);
            if !val.is_empty() {
                by_col.entry(cap[1].to_ascii_lowercase()).or_insert(val);
            }
        }
        let mut by_label: BTreeMap<String, String> = BTreeMap::new();
        let pair_pat = Regex::new(
            r#"(?is)<label\b[^>]*>(.*?)</label>\s*<div\b[^>]*>\s*<(?:p|label)\b[^>]*>(.*?)</(?:p|label)>"#,
        )
        .map_err(|_| schema())?;
        for cap in pair_pat.captures_iter(html) {
            let key = decode(&cap[1])
                .trim_start_matches('*')
                .trim_end_matches(['：', ':'])
                .trim()
                .to_owned();
            let val = decode(&cap[2]);
            if !key.is_empty() && !val.is_empty() {
                by_label.entry(key).or_insert(val);
            }
        }
        let pick = |cols: &[&str], labels: &[&str]| -> String {
            cols.iter()
                .find_map(|k| by_col.get(*k))
                .or_else(|| labels.iter().find_map(|k| by_label.get(*k)))
                .cloned()
                .unwrap_or_default()
        };
        let student_id = pick(&["col_xh"], &["学号"]);
        let name = pick(&["col_xm"], &["姓名"]);
        if student_id.is_empty() || name.is_empty() {
            return Err(schema());
        }
        Ok(Self {
            student_id,
            name,
            college: pick(&["col_zsjg_id", "col_jg_id"], &["学院名称", "学院"]),
            major: pick(
                &["col_zszyh_id", "col_zyh_id", "col_zy_id"],
                &["专业名称", "专业"],
            ),
            class_name: pick(&["col_bh_id"], &["班级名称", "班级"]),
            status: pick(&["col_xjztdm"], &["学籍状态"]),
        })
    }
}
#[derive(Debug, Serialize)]
pub struct Calendar {
    pub year: u16,
    pub term: u8,
    pub start: String,
    pub end: String,
    pub current_week: Option<u8>,
}
impl Calendar {
    pub fn parse(text: &str, today: Date) -> Result<Self> {
        let pat = Regex::new(
            r"(\d{4})-(\d{4})学年(\d+)学期[（(](\d{4}-\d{2}-\d{2})至(\d{4}-\d{2}-\d{2})[）)]",
        )
        .map_err(|_| schema())?;
        let captures = pat.captures(text).ok_or_else(schema)?;
        let start = captures[4].parse::<Date>().map_err(|_| schema())?;
        let end = captures[5].parse::<Date>().map_err(|_| schema())?;
        if end < start {
            return Err(schema());
        }
        let current_week = if (start..=end).contains(&today) {
            Some(
                u8::try_from(start.until(today).map_err(|_| schema())?.get_days() / 7 + 1)
                    .map_err(|_| schema())?,
            )
        } else {
            None
        };
        Ok(Self {
            year: captures[1].parse().map_err(|_| schema())?,
            term: captures[3].parse().map_err(|_| schema())?,
            start: start.to_string(),
            end: end.to_string(),
            current_week,
        })
    }
}
#[derive(Debug, Serialize)]
pub struct Course {
    pub course_id: String,
    pub title: String,
    pub teacher: String,
    pub place: String,
    pub weekday: u8,
    pub sessions: Vec<u8>,
    pub weeks: Vec<u8>,
}
#[derive(Debug, Serialize)]
pub struct Schedule {
    pub courses: Vec<Course>,
}
impl Schedule {
    pub fn filter_week(&self, week: u8) -> Vec<&Course> {
        self.courses
            .iter()
            .filter(|c| c.weeks.contains(&week))
            .collect()
    }
    pub fn filter_day(&self, week: u8, weekday: u8) -> Vec<&Course> {
        self.filter_week(week)
            .into_iter()
            .filter(|c| c.weekday == weekday)
            .collect()
    }
}
fn ranges(s: &str, max: u8) -> Result<Vec<u8>> {
    static TOKEN_PATTERN: LazyLock<std::result::Result<Regex, regex::Error>> = LazyLock::new(
        || {
            Regex::new(
                r"(?u)(单|双)?\s*第?\s*(\d+)\s*[周节]?(?:\s*[-~～—–至]\s*第?\s*(\d+)\s*[周节]?)?(?:\s*[（(]\s*([^）)]*)\s*[）)])?(?:\s*(单|双)\s*[周节]?)?",
            )
        },
    );
    let token_pat = TOKEN_PATTERN.as_ref().map_err(|_| schema())?;
    let mut found = BTreeSet::new();
    for raw_part in s.split([',', '，', '、', ';', '；']) {
        let part = raw_part.trim();
        if part.is_empty() {
            continue;
        }
        let mut last_end = 0;
        let mut matched_any = false;
        for cap in token_pat.captures_iter(part) {
            let whole = cap.get(0).ok_or_else(schema)?;
            if !part[last_end..whole.start()].trim().is_empty() {
                return Err(schema());
            }
            last_end = whole.end();
            matched_any = true;
            let lo = cap[2].parse::<u8>().map_err(|_| schema())?;
            let hi = match cap.get(3) {
                Some(m) => m.as_str().parse::<u8>().map_err(|_| schema())?,
                None => lo,
            };
            if lo == 0 || hi > max || hi < lo {
                return Err(schema());
            }
            let note = cap
                .get(1)
                .or_else(|| cap.get(4))
                .or_else(|| cap.get(5))
                .map(|m| m.as_str())
                .unwrap_or("");
            let parity = if note.contains('单') {
                Some(1)
            } else if note.contains('双') {
                Some(0)
            } else {
                None
            };
            found.extend((lo..=hi).filter(|n| parity.is_none_or(|p| n % 2 == p)));
        }
        if !matched_any || !part[last_end..].trim().is_empty() {
            return Err(schema());
        }
    }
    if found.is_empty() {
        return Err(schema());
    }
    Ok(found.into_iter().collect())
}
impl Course {
    pub(crate) fn parse(row: &Value) -> Result<Self> {
        let weekday = required(row, &["xqj"])
            .map_err(|_| schema_at("jw.parse.weekday_missing"))?
            .parse()
            .map_err(|_| schema_at("jw.parse.weekday"))?;
        if !(1..=7).contains(&weekday) {
            return Err(schema_at("jw.parse.weekday_range"));
        }
        Ok(Self {
            course_id: field(row, &["kch_id", "kch"]),
            title: required(row, &["kcmc"]).map_err(|_| schema_at("jw.parse.title"))?,
            teacher: field(row, &["xm"]),
            place: field(row, &["cdmc"]),
            weekday,
            sessions: ranges(
                &required(row, &["jc", "jcs"])
                    .map_err(|_| schema_at("jw.parse.sessions_missing"))?,
                24,
            )
            .map_err(|_| schema_at("jw.parse.sessions"))?,
            weeks: ranges(
                &required(row, &["zcd"]).map_err(|_| schema_at("jw.parse.weeks_missing"))?,
                64,
            )
            .map_err(|_| schema_at("jw.parse.weeks"))?,
        })
    }
}

#[derive(Debug, Serialize)]
pub struct Grade {
    pub title: String,
    pub course_id: String,
    pub class_id: String,
    pub score: String,
    pub credits: Option<f64>,
    pub grade_point: Option<f64>,
    pub nature: String,
    pub category: String,
}
impl Grade {
    pub(crate) fn parse(row: &Value) -> Result<Self> {
        fn number(row: &Value, key: &str) -> Result<Option<f64>> {
            let text = field(row, &[key]);
            if text.is_empty() || text == "--" {
                return Ok(None);
            }
            text.parse::<f64>()
                .ok()
                .filter(|n| n.is_finite() && *n >= 0.0)
                .map(Some)
                .ok_or_else(schema)
        }
        Ok(Self {
            title: required(row, &["kcmc"])?,
            course_id: field(row, &["kch_id", "kch"]),
            class_id: field(row, &["jxb_id", "jxbid", "jxbIds", "jxbh", "jxb"]),
            score: field(row, &["cj"]),
            credits: number(row, "xf")?,
            grade_point: number(row, "jd")?,
            nature: field(row, &["kcxzmc"]),
            category: field(row, &["kclbmc"]),
        })
    }
    fn passed(&self) -> bool {
        if let Ok(score) = self.score.parse::<f64>() {
            return score >= 60.0;
        }
        match self.score.as_str() {
            "优秀" | "良好" | "中等" | "合格" | "及格" | "通过" => true,
            "不及格" | "不合格" | "未通过" => false,
            _ => self.grade_point.is_some_and(|v| v > 0.0),
        }
    }
}
#[derive(Debug, Serialize)]
pub struct Grades {
    pub courses: Vec<Grade>,
    pub weighted_gpa: Option<f64>,
}
#[derive(Debug, Default, Serialize)]
pub struct CreditGroup {
    pub attempted: f64,
    pub earned: f64,
    pub weighted_gpa: Option<f64>,
}
impl CreditGroup {
    pub(crate) fn from_grades<'a>(rows: impl Iterator<Item = &'a Grade>) -> Self {
        let mut result = Self::default();
        let (mut points, mut denominator) = (0.0, 0.0);
        for row in rows {
            if let Some(credits) = row.credits {
                result.attempted += credits;
                if row.passed() {
                    result.earned += credits;
                }
                if let Some(gpa) = row.grade_point {
                    denominator += credits;
                    points += credits * gpa;
                }
            }
        }
        result.weighted_gpa = if denominator > 0.0 {
            Some(points / denominator)
        } else {
            None
        };
        result
    }
}
#[derive(Debug, Serialize)]
pub struct Credits {
    pub total: CreditGroup,
    pub by_nature: BTreeMap<String, CreditGroup>,
    pub by_category: BTreeMap<String, CreditGroup>,
}
impl Credits {
    pub(crate) fn from_grades(rows: &[Grade]) -> Self {
        fn group(rows: &[Grade], key: fn(&Grade) -> &str) -> BTreeMap<String, CreditGroup> {
            let mut groups: BTreeMap<&str, Vec<&Grade>> = BTreeMap::new();
            for row in rows {
                groups.entry(key(row)).or_default().push(row)
            }
            groups
                .into_iter()
                .map(|(name, data)| (name.to_owned(), CreditGroup::from_grades(data.into_iter())))
                .collect()
        }
        Self {
            total: CreditGroup::from_grades(rows.iter()),
            by_nature: group(rows, |r| &r.nature),
            by_category: group(rows, |r| &r.category),
        }
    }
}
#[derive(Debug, Serialize)]
pub struct GradeDetail {
    pub name: String,
    pub score: String,
    pub percentage: String,
}
#[derive(Debug, Serialize)]
pub struct Exam {
    pub title: String,
    pub course: String,
    pub date: String,
    pub time: String,
    pub location: String,
    pub seat: String,
}
#[derive(Debug, Serialize)]
pub struct Building {
    pub id: String,
    pub name: String,
}
#[derive(Debug, Serialize)]
pub struct Classroom {
    pub id: String,
    pub name: String,
    pub building: String,
    pub seats: String,
    pub campus: String,
}
