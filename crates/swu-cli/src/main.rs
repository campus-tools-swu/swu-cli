mod args;
mod display;
mod plugin;
mod services;
use args::*;
use clap::{CommandFactory, FromArgMatches};
use serde_json::json;
use std::{
    io::{self, IsTerminal, Write},
    path::PathBuf,
    time::Duration,
};
use swu_core::{ErrorCategory, JsonEnvelope, SwuError};

fn config_dir() -> Result<PathBuf, SwuError> {
    if let Some(dir) = std::env::var_os("SWU_CONFIG_DIR") {
        let path = PathBuf::from(dir);
        if path.is_absolute() {
            return Ok(path);
        }
        return Err(services::bad("SWU_CONFIG_DIR 必须为绝对路径"));
    }
    directories::ProjectDirs::from("cn", "SWU", "swu-cli")
        .map(|p| p.config_dir().to_owned())
        .ok_or_else(|| services::bad("无法确定配置目录"))
}
#[tokio::main]
async fn main() {
    let matches = Cli::command().get_matches();
    let mut parts = vec![];
    let mut current = &matches;
    while let Some((name, sub)) = current.subcommand() {
        parts.push(name);
        current = sub;
    }
    let command = parts.join(" ");
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    std::process::exit(run(cli, command).await)
}
async fn run(cli: Cli, command: String) -> i32 {
    let guarded = matches!(
        &cli.command,
        Cmd::Checkin {
            action: Checkin::Run { .. }
        }
    ) && ["SWU_PROBE_ONLY", "SWUDK_PROBE_ONLY"]
        .iter()
        .any(|k| std::env::var(k).as_deref() == Ok("1"));
    let result = async {
        if guarded {
            return Err(services::bad("只读模式已启用，无法提交查寝"));
        }
        match &cli.command {
            Cmd::Schedule {
                action: Schedule::Template { platform },
            } => {
                if !cli.json {
                    print!("{}", platform.template());
                    return Ok(None);
                }
                return Ok(Some(json!(platform.template())));
            }
            Cmd::Completions { shell } => {
                let mut bytes = Vec::new();
                clap_complete::generate(*shell, &mut Cli::command(), "swu", &mut bytes);
                let output =
                    String::from_utf8(bytes).map_err(|_| services::bad("无法生成补全脚本"))?;
                if !cli.json {
                    print!("{output}");
                    return Ok(None);
                }
                return Ok(Some(json!(output)));
            }
            _ => {}
        }
        let dir = config_dir()?;
        if cli.account.trim().is_empty() {
            return Err(services::bad("账号配置名称不能为空"));
        }
        if let Cmd::External(args) = &cli.command {
            let status = plugin::execute(args, &dir, &cli.account, cli.json)?;
            std::process::exit(status)
        }
        let store = swu_store::LocalStore::new(&dir);
        let ctx = services::Context {
            root: &dir,
            store: &store,
            account: &cli.account,
            timeout: Duration::from_secs(cli.timeout),
            utility_base: &cli.utility_base_url,
        };
        ctx.execute(&cli.command).await.map(Some)
    }
    .await;
    let (data, error, code) = match result {
        Ok(None) => return 0,
        Ok(v) => (v, None, 0),
        Err(e) if e.category == ErrorCategory::LockBusy && command == "checkin run" => {
            eprintln!("已有查寝任务正在运行");
            return 0;
        }
        Err(e) => {
            let code = if guarded
                || matches!(
                    e.category,
                    ErrorCategory::ConfigError | ErrorCategory::RateLimited
                ) {
                2
            } else {
                1
            };
            (None, Some(e), code)
        }
    };
    let mut stdout = io::stdout().lock();
    let write_result = if cli.json {
        let envelope = JsonEnvelope {
            ok: error.is_none(),
            command,
            data,
            error,
        };
        writeln!(stdout, "{}", json!(envelope))
    } else if let Some(e) = error {
        eprintln!("{} ({})", e.safe_message, e.stage);
        Ok(())
    } else if !cli.quiet {
        if let Some(v) = data {
            display::display(
                &mut stdout,
                &command,
                matches!(
                    cli.command,
                    Cmd::Jw {
                        action: Jw::Schedule { today: true, .. }
                    }
                ),
                &v,
                !cli.no_color
                    && io::stdout().is_terminal()
                    && std::env::var_os("NO_COLOR").is_none(),
            )
        } else {
            Ok(())
        }
    } else {
        Ok(())
    };
    if write_result.is_err() { 1 } else { code }
}
