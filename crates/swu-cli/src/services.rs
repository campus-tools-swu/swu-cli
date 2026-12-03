mod login;
use crate::args::*;
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Read, Write},
    time::Duration,
};
use swu_core::*;
use swu_jw::JwClient;
use swu_of::{CheckinService, Coordinates, Geocoder, OfClient, OfDormProvider};
use swu_store::LocalStore;

type Result<T> = std::result::Result<T, SwuError>;
pub fn bad(msg: &'static str) -> SwuError {
    SwuError::new(ErrorCategory::ConfigError, "cli", msg, false)
}
pub(super) fn prompt_line(prompt: &str, err_msg: &'static str) -> Result<String> {
    let mut err = io::stderr().lock();
    write!(err, "{prompt}").map_err(|_| bad(err_msg))?;
    err.flush().map_err(|_| bad(err_msg))?;
    drop(err);
    let mut buf = String::new();
    let size = io::stdin()
        .lock()
        .take(513)
        .read_line(&mut buf)
        .map_err(|_| bad(err_msg))?;
    if size > 512 {
        return Err(bad(err_msg));
    }
    Ok(buf.trim().to_owned())
}
pub(super) fn prompt_secret(prompt: &str, err_msg: &'static str) -> Result<String> {
    let config = rpassword::ConfigBuilder::new()
        .output_writer(io::stderr())
        .build();
    rpassword::prompt_password_with_config(prompt, config).map_err(|_| bad(err_msg))
}
fn missing() -> SwuError {
    SwuError::new(
        ErrorCategory::SessionExpired,
        "session",
        "请先使用 auth login 登录当前账号，或导入已有会话",
        false,
    )
}
fn value(v: impl serde::Serialize) -> Result<Value> {
    serde_json::to_value(v).map_err(|_| bad("无法生成输出"))
}

pub struct Context<'a> {
    pub root: &'a std::path::Path,
    pub store: &'a LocalStore,
    pub account: &'a str,
    pub timeout: Duration,
    pub utility_base: &'a str,
}
impl Context<'_> {
    fn geocoder(&self) -> Option<Geocoder> {
        if std::env::var("SWU_DISABLE_GEOCODING").as_deref() == Ok("1") {
            None
        } else {
            Some(Geocoder::from_env(self.timeout))
        }
    }
    fn of(&self) -> Result<(OfClient, String)> {
        let c = self.store.load_of(self.account)?.ok_or_else(missing)?;
        Ok((OfClient::new(c.token, self.timeout)?, c.student_id))
    }
    async fn import(&self, target: Target, piped: bool) -> Result<Value> {
        for domain in [Target::Of, Target::Jw] {
            if !matches!(
                (target, domain),
                (Target::All, _) | (Target::Of, Target::Of) | (Target::Jw, Target::Jw)
            ) {
                continue;
            }
            let prompt = match domain {
                Target::Of => {
                    "在 https://of.swu.edu.cn 完成登录，输入本人会话的 fighter-auth-token："
                }
                _ => "在 https://jw.swu.edu.cn 完成登录，输入本人教务 Cookie JSON 对象：",
            };
            let input = if piped {
                let mut buf = String::new();
                let size = io::stdin()
                    .lock()
                    .take(32769)
                    .read_line(&mut buf)
                    .map_err(|_| bad("读取凭据失败"))?;
                if size > 32768 {
                    return Err(bad("凭据过长"));
                }
                buf.trim_end_matches(['\r', '\n']).to_string()
            } else {
                prompt_secret(prompt, "无法读取终端凭据，请使用 --from-stdin")?
            };
            match domain {
                Target::Of => {
                    let token = swu_auth::validate_imported_of_token(&input)?;
                    let profile = OfClient::new(token.clone(), self.timeout)?
                        .profile()
                        .await?;
                    self.check_identity(&profile.student_id)?;
                    self.store.save_of(
                        self.account,
                        &OfCredential {
                            token,
                            student_id: profile.student_id,
                            source: CredentialSource::ImportedToken,
                        },
                    )?;
                }
                Target::Jw => {
                    let mut cred = JwCredential {
                        cookies_json: input.into(),
                        student_id: None,
                    };
                    let student_id = JwClient::new(&cred, self.timeout)?
                        .profile()
                        .await?
                        .student_id;
                    self.check_identity(&student_id)?;
                    cred.student_id = Some(student_id);
                    self.store.save_jw(self.account, &cred)?;
                }
                Target::All => {}
            }
        }
        Ok(json!({"imported":true}))
    }
    pub async fn execute(&self, cmd: &Cmd) -> Result<Value> {
        match cmd {
            Cmd::Auth { action } => match action {
                Auth::Status => Ok(
                    json!({"of_cached":self.store.load_of(self.account)?.is_some(),"jw_cached":self.store.load_jw(self.account)?.is_some()}),
                ),
                Auth::Logout => {
                    self.store.clear(self.account)?;
                    Ok(json!({"cleared":true}))
                }
                Auth::Login { target } => self.login(*target).await,
                Auth::ImportToken { from_stdin } => self.import(Target::Of, *from_stdin).await,
                Auth::ImportJw { from_stdin } => self.import(Target::Jw, *from_stdin).await,
            },
            Cmd::Doctor => {
                let mut result = json!({"captcha_mode":"prompt","lock":"available"});
                let guard = self.store.try_acquire(self.account)?;
                drop(guard);
                result["of"] = match self.store.load_of(self.account)? {
                    None => json!("no_session"),
                    Some(c) => match OfClient::new(c.token, self.timeout)?.profile().await {
                        Ok(_) => json!("ok"),
                        Err(e) => value(e.category)?,
                    },
                };
                result["jw"] = match self.store.load_jw(self.account)? {
                    None => json!("no_session"),
                    Some(c) => match JwClient::new(&c, self.timeout)?.profile().await {
                        Ok(_) => json!("ok"),
                        Err(e) => value(e.category)?,
                    },
                };
                Ok(result)
            }
            Cmd::Of { action } => {
                let (c, _) = self.of()?;
                match action {
                    Of::Profile => value(c.profile().await?),
                    Of::Dorm => {
                        let dorm = c.dorm().await?;
                        if let Some(coords) = dorm.coordinates {
                            let _ = self.store.remember(
                                &dorm.building,
                                &CoordinateRecord {
                                    lat: coords.latitude(),
                                    lon: coords.longitude(),
                                    source: CoordinateSource::Official,
                                    timestamp: epoch_millis(),
                                },
                            );
                        }
                        value(dorm)
                    }
                    Of::Leaves => value(c.leaves().await?),
                }
            }
            Cmd::Jw { action } => self.jw_read(action).await,
            Cmd::Dorm { action } => {
                let c = swu_utility::UtilityClient::new(self.utility_base, self.timeout)?;
                let room = match action {
                    Dorm::Buildings => return value(c.fetch_buildings().await?),
                    Dorm::Daily(r) | Dorm::Utility(r) | Dorm::Payments(r) => r,
                };
                let result = if room.auto {
                    let (office, _) = self.of()?;
                    c.query_auto(&OfDormProvider::new(&office), room.max_pages)
                        .await?
                } else {
                    c.query_utility(
                        room.building
                            .as_deref()
                            .ok_or_else(|| bad("请指定 --building 与 --room 或 --auto"))?,
                        room.room.as_deref().ok_or_else(|| bad("请指定 --room"))?,
                        room.max_pages,
                    )
                    .await?
                };
                match action {
                    Dorm::Daily(_) => value(result.daily),
                    Dorm::Payments(_) => value(result.payments),
                    _ => value(result),
                }
            }
            Cmd::Checkin { action } => self.checkin(action).await,
            Cmd::Ocr { action } => match action {
                Ocr::Status => Ok(json!({"mode":"prompt","interactive":true})),
                Ocr::Test { image_path } => {
                    let mut bytes = Vec::new();
                    std::fs::File::open(image_path)
                        .and_then(|f| f.take(1_048_577).read_to_end(&mut bytes))
                        .map_err(|_| bad("图片读取失败"))?;
                    match swu_ocr::PromptSolver.solve(&bytes)? {
                        CaptchaOutcome::Answer { .. } => Ok(json!({"entered":true})),
                        _ => Err(bad("需要交互终端并输入验证码")),
                    }
                }
            },
            _ => Err(bad("命令无效")),
        }
    }
    async fn checkin(&self, action: &Checkin) -> Result<Value> {
        if matches!(action, Checkin::Status | Checkin::Notify) {
            let day = self.store.load_day(self.account, &today_shanghai())?;
            if matches!(action, Checkin::Status) {
                return value(day);
            }
            let channels = swu_notify::configured_channels()?;
            if channels.is_empty() {
                return Err(bad("请配置至少一个通知通道"));
            }
            let statuses = swu_notify::dispatch(
                &channels,
                "西南大学查寝日报",
                &swu_notify::daily_summary(&day),
            )
            .await;
            return value(statuses);
        }
        match action {
            Checkin::Doctor(p) => {
                let coord = position(p)?;
                // Doctor deliberately avoids the session vault and status store.
                let named = self
                    .account
                    .bytes()
                    .all(|b| b.is_ascii_digit())
                    .then_some(self.account);
                let creds = self.credentials(named)?;
                value(
                    CheckinService::doctor(&self.auth_engine()?, &creds, coord, self.timeout)
                        .await?,
                )
            }
            Checkin::Probe(p) => {
                let (client, id) = self.of()?;
                let geocoder = self.geocoder();
                value(
                    CheckinService::new(&client, &id)
                        .probe_with_fallback(position(p)?, geocoder.as_ref(), Some(self.store))
                        .await?,
                )
            }
            Checkin::Run { position: p, token } => {
                let guard = self.store.try_acquire(self.account)?;
                let coords = position(p)?;
                let env_token = std::env::var("SWU_TOKEN").ok().filter(|v| !v.is_empty());
                let raw_token = token.as_deref().or(env_token.as_deref());
                let (client, id) = if let Some(raw) = raw_token {
                    let token = swu_auth::validate_imported_of_token(raw)?;
                    let id = if self.account != "default"
                        && self.account.bytes().all(|c| c.is_ascii_digit())
                    {
                        self.account.to_owned()
                    } else if let Some(id) = self.cached_identity()? {
                        id
                    } else if self.account != "default" {
                        self.account.to_owned()
                    } else {
                        return Err(bad(
                            "请用 --account 学号指定令牌对应身份，或先导入已验证会话",
                        ));
                    };
                    (OfClient::new(token, self.timeout)?, id)
                } else {
                    self.of()?
                };
                let geocoder = self.geocoder();
                value(
                    CheckinService::new(&client, &id)
                        .run_locked_with_fallback(
                            coords,
                            guard,
                            self.store,
                            geocoder.as_ref(),
                            Some(self.store),
                            self.account,
                        )
                        .await?,
                )
            }
            _ => Err(bad("命令无效")),
        }
    }
}
fn position(p: &Position) -> Result<Option<Coordinates>> {
    p.latitude
        .zip(p.longitude)
        .map(|(lat, lon)| Coordinates::new(lat, lon))
        .transpose()
}
async fn term_for(c: &JwClient, t: &Term) -> Result<(u16, u8)> {
    if let (Some(y), Some(s)) = (t.year, t.term) {
        return Ok((y, s));
    }
    let cal = c.calendar().await?;
    Ok((t.year.unwrap_or(cal.year), t.term.unwrap_or(cal.term)))
}
async fn jw(c: JwClient, a: &Jw) -> Result<Value> {
    match a {
        Jw::Profile => value(c.profile().await?),
        Jw::Calendar => value(c.calendar().await?),
        Jw::Grades(t) | Jw::Exams(t) | Jw::Credits(t) => {
            let (y, s) = term_for(&c, t).await?;
            match a {
                Jw::Grades(_) => value(c.grades(y, s).await?),
                Jw::Exams(_) => value(c.exams(y, s).await?),
                _ => value(c.credits(y, s).await?),
            }
        }
        Jw::Schedule { term, week, today } => {
            if *today {
                let cal = c.calendar().await?;
                if term.year.is_some_and(|year| year != cal.year)
                    || term.term.is_some_and(|t| t != cal.term)
                {
                    return Err(bad("今日课表仅适用于当前学期"));
                }
                let Some(week) = cal.current_week else {
                    return Ok(json!([]));
                };
                let schedule = c.schedule(cal.year, cal.term).await?;
                let day = now_shanghai().weekday().to_monday_one_offset() as u8;
                return value(schedule.filter_day(week, day));
            }
            let (y, s) = term_for(&c, term).await?;
            let schedule = c.schedule(y, s).await?;
            if let Some(w) = week {
                return value(schedule.filter_week(*w));
            }
            value(schedule)
        }
        Jw::GradeDetail {
            year,
            term,
            class_id,
        } => value(c.grade_details(*year, *term, class_id).await?),
        Jw::Buildings { term, campus } => {
            let (y, s) = term_for(&c, term).await?;
            value(c.buildings(y, s, campus).await?)
        }
        Jw::Classrooms {
            term,
            campus,
            building,
            weeks,
            weekdays,
            periods,
        } => {
            let (y, s) = term_for(&c, term).await?;
            value(
                c.classrooms(y, s, campus, building, weeks, weekdays, periods)
                    .await?,
            )
        }
    }
}
