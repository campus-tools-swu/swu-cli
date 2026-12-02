/// Suppress the whole line when it contains a sensitive field or a URL with a query.
pub fn redact(input: &str) -> String {
    input
        .lines()
        .map(|line| {
            let lower = line.to_ascii_lowercase();
            if [
                "password",
                "token",
                "ticket",
                "captcha",
                "state",
                "code",
                "cookie",
                "authorization",
            ]
            .iter()
            .any(|key| lower.contains(key))
                || (lower.contains("://") && lower.contains('?'))
            {
                "<redacted>"
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn removes_sensitive_lines() {
        assert_eq!(redact("ready\nCookie: canary"), "ready\n<redacted>");
    }
    #[test]
    fn secret_format() {
        let val = crate::SecretString::from("canary");
        assert_eq!(format!("{val} {val:?}"), "<redacted> <redacted>");
    }
}
