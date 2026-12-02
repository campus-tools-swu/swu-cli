# swu-cli

在终端查询西南大学的课表、成绩、考试、宿舍水电和办事大厅信息。命令名为 `swu`，支持按账号配置保存会话，使用 `--json` 可将结果交给其他程序处理。此项目由社区维护。

## 安装与首次查询

在仓库根目录使用 Rust stable 构建并安装。

```sh
cargo install --locked --path crates/swu-cli
swu --version
swu auth login --target jw
swu jw schedule --today
```

登录时在交互终端按提示处理验证码。`--target of` 用于办事大厅，`--target all` 用于两个域。如需使用已取得的本人会话，运行 `swu auth import-token` 或 `swu auth import-jw`，在隐藏输入提示中提供对应凭据。`swu auth status` 显示当前配置的本地缓存状态，`swu auth logout` 清除所选配置的办事大厅与教务会话。

发布流程为 Windows、macOS 和 Linux musl 的 x86_64、ARM64 生成归档。选择操作系统与处理器匹配的文件，使用同一版本的 `SHA256SUMS` 核对 SHA-256，然后将解压后的 `swu` 或 `swu.exe` 放入 PATH。发布附件还包括 Shell 和 PowerShell 安装脚本、Homebrew formula 与 Scoop manifest。[校验与打包](docs/release.md) · [版本与附件](https://github.com/Maximora-byte/swu-cli/releases)

## 常用命令

| 想做什么 | 命令 |
| --- | --- |
| 查询当学期校历、当前教学周 | `swu jw calendar` |
| 查看第 6 周课表 | `swu jw schedule --week 6` |
| 查看成绩、学分汇总和考试 | `swu jw grades`、`swu jw credits`、`swu jw exams` |
| 查询楼栋和空教室的筛选条件 | `swu jw buildings --help`、`swu jw classrooms --help` |
| 查询本人宿舍和请假记录 | `swu of dorm`、`swu of leaves` |
| 查看水电系统楼栋及本宿舍用量 | `swu dorm buildings`、`swu dorm utility --auto` |
| 手动指定宿舍查询缴费记录 | `swu dorm payments --building BUILDING_ID --room ROOM` |
| 只读检查当天查寝条件 | `swu checkin probe` |
| 查看本地当日尝试记录 | `swu checkin status` |
| 向已配置的通道发送当日摘要 | `swu checkin notify` |
| 为 Bash 生成补全 | `swu completions bash` |

`--account NAME` 选择独立配置，默认名是 `default`。年份为学年起始年，例如 `swu --json jw grades --year 2025 --term 1`。水电查询通常需要校园网；可通过 `--utility-base-url` 指定实际校园服务地址。楼栋匹配有歧义时，先使用 `dorm buildings` 查出楼栋 ID，再用 `--building` 和 `--room` 查询。

## 查寝与通知

`checkin probe` 适合先检查请假、任务和完成状态。需要核验位置时，提供本人当时的 `--latitude` 和 `--longitude`。`checkin run` 会向学校提交，提交后通过当日任务回查确认结果。遇到“结果待确认”时请先在办事大厅查看。设置 `SWU_PROBE_ONLY=1` 会拦截提交命令。

通知读取本地状态文件，摘要包含状态和次数。部署模板默认执行只读命令。`swu schedule template windows|macos|systemd|github-actions` 可输出对应模板，将最后一个参数替换为目标平台。[配置、计划任务与安全边界](docs/security.md)

## 开发

```sh
cargo fetch --locked
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --offline --workspace
cargo deny check
cargo audit
```

测试使用本机模拟服务和合成凭据。校内接口与真实账号的兼容性需要在对应网络环境另行验收。当前验证码输入由用户完成。

[插件开发](docs/plugin-dev.md) · [第三方来源](THIRD_PARTY_NOTICES.md) · [AGPL-3.0-only 许可证](LICENSE)
