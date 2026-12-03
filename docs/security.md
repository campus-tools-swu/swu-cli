# 配置与安全边界

## 账号和会话

`--account` 选择当前配置。默认使用操作系统用户配置目录，也可通过绝对路径 `SWU_CONFIG_DIR` 显式指定。办事大厅和教务会话分别保存，配置目录名由配置名的 SHA-256 派生。导入操作调用相应域的个人信息接口验证会话。清除本地缓存使用 `swu --account NAME auth logout`；需要撤销服务器会话时请通过学校系统退出。

Windows 使用当前用户的 DPAPI 保护落盘的凭据。Unix 会话文件仅允许拥有者访问，私有目录要求 0700；同一用户或管理员仍具有访问能力。账户密码存储后端在 macOS 使用 Keychain，在 Linux 桌面使用 Secret Service。无桌面服务的 Linux 环境使用 XChaCha20-Poly1305 加密和独立的 0600 密钥文件；可使用 `SWU_VAULT_KEY` 指定独立保管的 32 字节密钥，编码为 64 个十六进制字符。备份授权范围应覆盖整个凭据目录。

交互式终端登录不设本地每日次数限额，已有会话可直接用于只读查询。`auth import-token --from-stdin` 和 `auth import-jw --from-stdin` 从标准输入读取一行，可配合密码管理器管道使用。`swu checkin run` 也支持通过环境变量 `SWU_TOKEN`（或 `--token` 参数；未缓存身份时需配合 `--account 学号`）传入办事大厅令牌；应优先使用 `auth import-token --from-stdin` 或 `SWU_TOKEN`，避免将明文凭据写在 `--token` 等命令行参数中暴露给 shell 历史和进程检查工具。

所有 HTTP 客户端均禁用自动重定向；登录阶段仅允许在学校白名单源（`idm.swu.edu.cn`、`uaaap.swu.edu.cn`、`of.swu.edu.cn`、`jw.swu.edu.cn`）之间按步骤校验跳转（含将学校遗留 `http://idm.swu.edu.cn` 与 `http://jw.swu.edu.cn` 登录/教务路径规范升级为 HTTPS），业务接口拒绝一切 3xx 响应。办事大厅（`of.swu.edu.cn`）OAuth 登录会将 `redirect_uri` 中冗余的 `:443` 规范化后再发起授权；当 `/cas/oauth2.0/callbackAuthorize` 返回 HTTP `412` 时，仅在严格校验同源同路径与单 `ticket` 参数后经 `transform_ticket` 拼接 `@@hxbeat` 构造联邦回调 `code`，并跟随 `of.swu.edu.cn/cas/login` 与 `resolve-cas-return` 落地至 `/&ticket=...` 提取交换票据。教务（`jw.swu.edu.cn`）登录后依次通过 `xsxxwh_cxCkDgxsxx.html`、`xsgrxxwh_cxXsgrxx.html`（当 JSON 接口返回 `null` 时）与 `index_initMenu.html` 核验学号一致性，并仅提取 `/jwglxt` 作用域的会话 Cookie。验证码以单宽纯 ASCII 渲染并始终由用户在交互终端人工输入；单次登录遇到验证码错误时自动刷新图片，最多允许 3 次人工验证码尝试，密码错误或账户锁定则立即中止。

## 查寝

`SWU_PROBE_ONLY=1` 或兼容变量 `SWUDK_PROBE_ONLY=1` 会使 `checkin run` 以退出码 2 结束。

`checkin probe` 与 `checkin run` 按以下顺序解析宿舍坐标（GCJ-02 坐标系）：
- 若显式成对提供 `--latitude` 与 `--longitude`，优先使用用户给定坐标；
- 否则按三级回退依次尝试：
  1. 学校 `getDormitory` 接口返回的宿舍坐标；
  2. 可选地图地理编码：配置 `SWU_AMAP_KEY`（或兼容变量 `SWUDK_AMAP_KEY`）时优先调用高德地理编码，未配置或未命中时回退至零配置 OSM Nominatim 并将 WGS-84 转换为 GCJ-02；所有地理编码结果均严格约束在北碚/荣昌校区地理边界内，设置 `SWU_DISABLE_GEOCODING=1` 可完全禁用网络地理编码；
  3. 本地宿舍坐标历史缓存。

无论坐标来自显式参数还是上述三级回退中的哪一级，正式提交前始终先检查身份、完整分页请假记录与当日任务，再执行且仅执行一次只读 `cqlc/verify` 校方范围核验（必须返回 `isArea == true`），通过后最多提交一次。提交后最多执行 4 次只读回查确认结果；确认失败时请在办事大厅手工查看。遇到运行锁竞争，`checkin run` 仅向标准错误报告已有任务，退出码为 0，且标准输出为空。自动化程序应处理这一分支。

本地当日状态只包含日期、时间戳、状态、阶段和错误类别。通知通过这些枚举生成中文摘要。查询命令本身可能返回个人资料、房间号和成绩，公开 CI 应避免输出私人查询结果。

## 通知

`swu checkin notify` 显式发送本地当日摘要，并返回每个通道的投递状态。自动化调用方应检查每一项的 `delivered` 字段。

| 通道 | 变量 |
| --- | --- |
| Telegram | `SWU_TELEGRAM_BOT_TOKEN`、`SWU_TELEGRAM_CHAT_ID` |
| SMTP | `SWU_SMTP_HOST`、`SWU_SMTP_FROM`、`SWU_SMTP_TO`；`SWU_SMTP_PORT` 取 587（STARTTLS，默认）或 465（TLS）。认证时同时设置 `SWU_SMTP_USERNAME` 和 `SWU_SMTP_PASSWORD` |
| Webhook | `SWU_WEBHOOK_URL`；可选 `SWU_WEBHOOK_HEADERS` 为 JSON 字符串映射，`SWU_WEBHOOK_TEMPLATE` 为 JSON 对象 |

Webhook 模板的字符串值支持 `{title}` 和 `{body}`。飞书自定义机器人文本模板可写成 `{"msg_type":"text","content":{"text":"{title}\n{body}"}}`。HTTP 通道拒绝重定向，外部 Webhook 使用 HTTPS，回环地址可用于本机测试。Webhook 成功表示接收端返回 HTTP 2xx；最终投递以接收端为准。

## 计划任务

- Windows 在已安装 `swu.exe` 的用户环境运行 `templates/windows.ps1`，注册每日 21:00 读取本地状态的任务。
- macOS 将 `templates/macos.plist` 内的程序路径改成 `command -v swu` 返回的绝对路径，复制至 `~/Library/LaunchAgents/edu.swu.cli.status.plist`，再执行 `launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/edu.swu.cli.status.plist`。Windows 和 macOS 模板使用系统当地时间。
- Linux 将 `templates/systemd/swu.service`、`swu.timer` 复制到 `~/.config/systemd/user/`，在 service 的 `ExecStart` 填写可执行文件路径，然后执行 `systemctl --user daemon-reload` 和 `systemctl --user enable --now swu.timer`。使用 `journalctl --user -u swu.service` 查看运行结果。
- GitHub Actions 将模板复制到可信私有仓库的 `.github/workflows/`。注册标签为 `swu-status` 的自托管运行器，确保运行器账号能执行 `swu` 且拥有对应状态目录。工作流每天北京时间 21:00 读取本机状态，也可手动触发。
