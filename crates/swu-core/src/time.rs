use jiff::{
    Timestamp, Zoned,
    tz::{Offset, TimeZone},
};
pub fn now_shanghai() -> Zoned {
    in_shanghai(Timestamp::now())
}
fn in_shanghai(instant: Timestamp) -> Zoned {
    instant.to_zoned(TimeZone::fixed(Offset::constant(8)))
}
pub fn today_shanghai() -> String {
    now_shanghai().date().to_string()
}
pub fn epoch_millis() -> i64 {
    Timestamp::now().as_millisecond()
}
pub trait Clock: Send + Sync {
    fn today_shanghai(&self) -> String;
    fn epoch_millis(&self) -> i64;
}
pub struct SystemClock;
impl Clock for SystemClock {
    fn today_shanghai(&self) -> String {
        today_shanghai()
    }
    fn epoch_millis(&self) -> i64 {
        epoch_millis()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shanghai_date_rolls_over_at_sixteen_utc() {
        let before: Timestamp = "2026-12-31T15:59:59Z".parse().unwrap();
        let after: Timestamp = "2026-12-31T16:00:00Z".parse().unwrap();
        assert_eq!(in_shanghai(before).date().to_string(), "2026-12-31");
        assert_eq!(in_shanghai(after).date().to_string(), "2027-01-01");
    }
}
