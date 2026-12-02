use comfy_table::{Cell, Color, Table, presets::UTF8_FULL_CONDENSED};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    io::{self, Write},
};

pub fn display(
    out: &mut dyn Write,
    command: &str,
    today: bool,
    v: &Value,
    color: bool,
) -> io::Result<()> {
    match command {
        "jw schedule" => schedule(out, v, today),
        "jw grades" => {
            let mut table = table();
            table.set_header(["课程", "成绩", "学分", "绩点"]);
            for row in rows(&v["courses"]) {
                table.add_row(["title", "score", "credits", "grade_point"].map(|k| cell(&row[k])));
            }
            writeln!(out, "{table}")?;
            writeln!(
                out,
                "加权平均绩点  {}",
                v["weighted_gpa"]
                    .as_f64()
                    .map_or_else(|| "—".into(), |g| format!("{g:.2}"))
            )
        }
        "dorm utility" => {
            let mut amount = Cell::new(cell(&v["basic"]["current_remaining_amount"]));
            if color {
                amount = amount.fg(Color::Green)
            }
            let mut summary = table();
            summary.add_row([Cell::new("当前余额"), amount]);
            writeln!(out, "{summary}")?;
            render(out, v)
        }
        _ => render(out, v),
    }
}
fn table() -> Table {
    let mut t = Table::new();
    t.load_preset(UTF8_FULL_CONDENSED);
    t
}
fn rows(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
fn periods(v: &Value) -> impl Iterator<Item = u64> + '_ {
    rows(&v["sessions"]).iter().filter_map(Value::as_u64)
}
fn schedule(out: &mut dyn Write, v: &Value, today: bool) -> io::Result<()> {
    let courses = if v.is_object() {
        rows(&v["courses"])
    } else {
        rows(v)
    };
    if courses.is_empty() {
        return writeln!(out, "无课程");
    }
    let mut t = table();
    if today {
        t.set_header(["节次", "课程", "地点", "教师"]);
        let mut sorted = courses.iter().collect::<Vec<_>>();
        sorted.sort_by_key(|r| periods(r).min());
        for row in sorted {
            t.add_row(["sessions", "title", "place", "teacher"].map(|k| cell(&row[k])));
        }
    } else {
        t.set_header([
            "节次", "周一", "周二", "周三", "周四", "周五", "周六", "周日",
        ]);
        let sessions: BTreeSet<_> = courses.iter().flat_map(periods).collect();
        for p in sessions {
            let mut slots = vec![p.to_string()];
            for day in 1..=7 {
                slots.push(
                    courses
                        .iter()
                        .filter(|r| {
                            r["weekday"].as_u64() == Some(day) && periods(r).any(|n| n == p)
                        })
                        .map(|r| format!("{} {}", cell(&r["title"]), cell(&r["place"])))
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
            }
            t.add_row(slots);
        }
    }
    writeln!(out, "{t}")
}
pub fn render(out: &mut dyn Write, v: &Value) -> io::Result<()> {
    match v {
        Value::Array(r) if r.is_empty() => writeln!(out, "（无记录）"),
        Value::Array(r) if r.iter().all(Value::is_object) => {
            let headers = r
                .iter()
                .filter_map(Value::as_object)
                .flat_map(|o| o.keys())
                .collect::<BTreeSet<_>>();
            let mut t = table();
            t.set_header(headers.iter().map(|k| clean(k)));
            for row in r {
                t.add_row(headers.iter().map(|k| cell(&row[*k])));
            }
            writeln!(out, "{t}")
        }
        Value::Object(o) => {
            for (k, v) in o {
                let key = clean(k);
                if v.is_array() || v.is_object() {
                    writeln!(out, "{key}")?;
                    render(out, v)?;
                } else {
                    writeln!(out, "{key}  {}", cell(v))?
                }
            }
            Ok(())
        }
        _ => writeln!(out, "{}", cell(v)),
    }
}
fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}
fn cell(v: &Value) -> String {
    match v {
        Value::String(s) => clean(s),
        Value::Null => "—".to_owned(),
        v => v.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn today_is_sorted_and_escapes_control_sequences() {
        let courses =
            serde_json::json!([{"title":"B","sessions":[4]},{"title":"A\u{001b}","sessions":[1]}]);
        let mut output = Vec::new();
        schedule(&mut output, &courses, true).unwrap();
        let text = String::from_utf8(output).unwrap();
        assert!(text.find("A").unwrap() < text.find("B").unwrap());
        assert!(!text.contains('\u{001b}'));
    }
}
