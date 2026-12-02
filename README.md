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

登录时在交互终端按提示人工输入验证码（单次登录最多允许 3 次验证码尝试）。`--target of` 用于办事大厅，`--target all`（默认）用于两个域。如需使用已取得的本人会话，运行 `swu auth import-token` 或 `swu auth import-jw`（支持 `--from-stdin` 从标准输入读取一行），在隐藏输入提示中提供对应凭据。`swu auth status` 显示当前配置的本地缓存状态，`swu auth logout` 清除所选配置的办事大厅与教务会话。

发布流程为 Windows、macOS 和 Linux musl 的 x86_64、ARM64 生成归档。选择操作系统与处理器匹配的文件，使用同一版本的 `SHA256SUMS` 核对 SHA-256，然后将解压后的 `swu` 或 `swu.exe` 放入 PATH。发布附件还包括 Shell 和 PowerShell 安装脚本、Homebrew formula 与 Scoop manifest。[校验与打包](docs/release.md) · [版本与附件](https://github.com/Maximora-byte/swu-cli/releases)

## 常用命令

| 想做什么 | 命令 |
| --- | --- |
| 检查本地锁与已缓存会话状态 | `swu doctor` |
| 查询当学期校历、当前教学周 | `swu jw calendar` |
| 查看今日课表或第 6 周课表 | `swu jw schedule --today`、`swu jw schedule --week 6` |
| 查看教务个人信息、成绩、学分汇总和考试 | `swu jw profile`、`swu jw grades`、`swu jw credits`、`swu jw exams` |
| 查看单门课程成绩明细 | `swu jw grade-detail --year 2025 --term 1 --class-id CLASS_ID` |
| 查询楼栋和空教室的筛选条件 | `swu jw buildings --help`、`swu jw classrooms --help` |
| 查询办事大厅身份、本人宿舍和请假记录 | `swu of profile`、`swu of dorm`、`swu of leaves` |
| 查看水电系统楼栋、本宿舍用量与每日记录 | `swu dorm buildings`、`swu dorm utility --auto`、`swu dorm daily --auto` |
| 手动指定宿舍查询缴费记录 | `swu dorm payments --building BUILDING_ID --room ROOM` |
| 只读检查当天查寝条件或实时自检 | `swu checkin probe`、`swu checkin doctor` |
| 执行查寝提交、查看本地当日状态或发送摘要 | `swu checkin run`、`swu checkin status`、`swu checkin notify` |
| 查看验证码交互模式或测试本地图片渲染 | `swu ocr status`、`swu ocr test IMAGE_PATH` |
| 为 Bash 生成补全 | `swu completions bash` |

全局选项：`--json` 输出 JSON 信封，`--account NAME` 选择独立配置（默认 `default`），`--timeout SECONDS` 设置超时（`1..=120`，默认 `15`），`--quiet` 静默非 JSON 正常输出，`--no-color` 禁用着色（亦支持 `NO_COLOR`），`--captcha-mode prompt` 指定终端人工验证码模式（唯一支持值），`--utility-base-url URL` 指定水电服务地址（默认 `http://211.83.23.198`）。年份为学年起始年，例如 `swu --json jw grades --year 2025 --term 1`。水电查询通常需要校园网；楼栋匹配有歧义时，先使用 `dorm buildings` 查出楼栋 ID，再用 `--building` 和 `--room` 查询（可用 `--max-pages` 调整分页上限，默认 10）。

## 查寝与通知

`checkin probe` 适合只读检查请假、任务、完成状态和位置核验；`checkin run` 用于提交当日查寝。两者在解析宿舍坐标时遵循统一规则：显式成对传入 `--latitude` 与 `--longitude`（GCJ-02）时优先使用；否则按三级回退依次尝试学校 `getDormitory` 返回的坐标、可选地图地理编码（配置 `SWU_AMAP_KEY` 或兼容变量 `SWUDK_AMAP_KEY` 时优先使用高德地理编码，未配置或未命中时回退至零配置 OSM Nominatim 并将 WGS-84 转换为 GCJ-02，结果严格约束在北碚/荣昌校区边界内；设置 `SWU_DISABLE_GEOCODING=1` 可禁用网络地理编码）、以及本地宿舍坐标历史缓存。无论坐标来源如何，正式查寝提交前始终先执行一次只读 `cqlc/verify` 核验（须 `isArea == true`），再最多提交一次，并在提交后最多执行 4 次只读回查确认结果。遇到“结果待确认”时请先在办事大厅查看。

`swu checkin run` 除使用本地已缓存会话外，也支持通过环境变量 `SWU_TOKEN`（或 `--token` 参数；未缓存身份时需同时指定 `--account 学号`）提供令牌。建议优先使用 `swu auth import-token --from-stdin` 或 `SWU_TOKEN`，避免在命令行参数中直接传入 `--token` 导致凭据残留在 shell 历史或进程列表中。设置 `SWU_PROBE_ONLY=1`（或 `SWUDK_PROBE_ONLY=1`）会拦截 `checkin run` 提交命令。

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

测试使用本机模拟服务和合成凭据。校内接口与真实账号的兼容性需要在对应网络环境另行验收。当前验证码输入由用户人工完成。

[插件开发](docs/plugin-dev.md) · [第三方来源](THIRD_PARTY_NOTICES.md) · [AGPL-3.0-only 许可证](LICENSE)
