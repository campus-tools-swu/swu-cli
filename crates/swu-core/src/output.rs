use serde::Serialize;
#[repr(u8)]
pub enum ExitCode {
    Ok = 0,
    Error = 1,
    UsageOrGuard = 2,
}
#[derive(Serialize)]
pub struct JsonEnvelope<T> {
    pub ok: bool,
    pub command: String,
    pub data: Option<T>,
    pub error: Option<crate::SwuError>,
}
