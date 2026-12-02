use clap::{Args, Parser, Subcommand, ValueEnum};
use std::{ffi::OsString, path::PathBuf};

#[derive(Parser)]
#[command(name = "swu", version, about = "西南大学校园服务命令行")]
pub struct Cli {
    #[arg(long, global = true)]
    pub json: bool,
    #[arg(long, global = true, default_value = "default")]
    pub account: String,
    #[arg(long,global=true,default_value_t=15,value_parser=clap::value_parser!(u64).range(1..=120))]
    pub timeout: u64,
    #[arg(long, global = true)]
    pub quiet: bool,
    #[arg(long, global = true)]
    pub no_color: bool,
    /// 在终端显示验证码，由本人输入。
    #[arg(long,global=true,value_parser=["prompt"],default_value="prompt")]
    pub captcha_mode: String,
    #[arg(long,global=true,default_value=swu_utility::DEFAULT_BASE)]
    pub utility_base_url: String,
    #[command(subcommand)]
    pub command: Cmd,
}
#[derive(Subcommand)]
pub enum Cmd {
    Auth {
        #[command(subcommand)]
        action: Auth,
    },
    Doctor,
    Jw {
        #[command(subcommand)]
        action: Jw,
    },
    Of {
        #[command(subcommand)]
        action: Of,
    },
    Checkin {
        #[command(subcommand)]
        action: Checkin,
    },
    Dorm {
        #[command(subcommand)]
        action: Dorm,
    },
    Ocr {
        #[command(subcommand)]
        action: Ocr,
    },
    Completions {
        shell: clap_complete::Shell,
    },
    Schedule {
        #[command(subcommand)]
        action: Schedule,
    },
    #[command(external_subcommand)]
    External(Vec<OsString>),
}
#[derive(Subcommand)]
pub enum Auth {
    Login {
        #[arg(long, value_enum, default_value = "all")]
        target: Target,
    },
    ImportToken {
        #[arg(long)]
        from_stdin: bool,
    },
    ImportJw {
        #[arg(long)]
        from_stdin: bool,
    },
    Status,
    Logout,
}
#[derive(Clone, Copy, ValueEnum)]
pub enum Target {
    Of,
    Jw,
    All,
}
#[derive(Subcommand)]
pub enum Of {
    Profile,
    Dorm,
    Leaves,
}
#[derive(Args)]
pub struct Term {
    #[arg(long)]
    pub year: Option<u16>,
    #[arg(long)]
    pub term: Option<u8>,
}
#[derive(Subcommand)]
pub enum Jw {
    Profile,
    Calendar,
    Schedule {
        #[command(flatten)]
        term: Term,
        #[arg(long,conflicts_with="today",value_parser=clap::value_parser!(u8).range(1..=64))]
        week: Option<u8>,
        #[arg(long)]
        today: bool,
    },
    Grades(Term),
    Exams(Term),
    Credits(Term),
    GradeDetail {
        #[arg(long)]
        year: u16,
        #[arg(long)]
        term: u8,
        #[arg(long)]
        class_id: String,
    },
    Buildings {
        #[command(flatten)]
        term: Term,
        #[arg(long, default_value = "")]
        campus: String,
    },
    Classrooms {
        #[command(flatten)]
        term: Term,
        #[arg(long)]
        campus: String,
        #[arg(long)]
        building: String,
        #[arg(long, value_delimiter = ',', required = true)]
        weeks: Vec<u8>,
        #[arg(long, value_delimiter = ',', required = true)]
        weekdays: Vec<u8>,
        #[arg(long, value_delimiter = ',', required = true)]
        periods: Vec<u8>,
    },
}
#[derive(Args)]
pub struct Position {
    #[arg(long, requires = "longitude")]
    pub latitude: Option<f64>,
    #[arg(long, requires = "latitude")]
    pub longitude: Option<f64>,
}
#[derive(Subcommand)]
pub enum Checkin {
    Probe(Position),
    Doctor(Position),
    Status,
    Run {
        #[command(flatten)]
        position: Position,
        #[arg(long)]
        token: Option<String>,
    },
    Notify,
}
#[derive(Args)]
pub struct Room {
    #[arg(long, conflicts_with = "auto", requires = "room")]
    pub building: Option<String>,
    #[arg(long, requires = "building")]
    pub room: Option<String>,
    #[arg(long)]
    pub auto: bool,
    #[arg(long, default_value_t = 10)]
    pub max_pages: usize,
}
#[derive(Subcommand)]
pub enum Dorm {
    Buildings,
    Utility(Room),
    Daily(Room),
    Payments(Room),
}
#[derive(Subcommand)]
pub enum Ocr {
    Status,
    Test { image_path: PathBuf },
}
#[derive(Subcommand)]
pub enum Schedule {
    Template {
        #[arg(value_enum)]
        platform: Platform,
    },
}
#[derive(Clone, ValueEnum)]
pub enum Platform {
    Windows,
    Macos,
    Systemd,
    GithubActions,
}
impl Platform {
    pub fn template(&self) -> &'static str {
        match self {
            Self::Windows => include_str!("../../../templates/windows.ps1"),
            Self::Macos => include_str!("../../../templates/macos.plist"),
            Self::GithubActions => include_str!("../../../templates/github-actions.yml"),
            Self::Systemd => concat!(
                "# swu.service\n",
                include_str!("../../../templates/systemd/swu.service"),
                "\n# swu.timer\n",
                include_str!("../../../templates/systemd/swu.timer")
            ),
        }
    }
}
