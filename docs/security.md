# 配置与安全边界

## 账号和会话

`--account` 选择当前配置。默认使用操作系统用户配置目录，也可通过绝对路径 `SWU_CONFIG_DIR` 显式指定。办事大厅和教务会话分别保存，配置目录名由配置名的 SHA-256 派生。导入操作调用相应域的个人信息接口验证会话。清除本地缓存使用 `swu --account NAME auth logout`；需要撤销服务器会话时请通过学校系统退出。

Windows 使用当前用户的 DPAPI 保护落盘的凭据。Unix 会话文件仅允许拥有者访问，私有目录要求 0700；同一用户或管理员仍具有访问能力。账户密码存储后端在 macOS 使用 Keychain，在 Linux 桌面使用 Secret Service。无桌面服务的 Linux 环境使用 XChaCha20-Poly1305 加密和独立的 0600 密钥文件；可使用 `SWU_VAULT_KEY` 指定独立保管的 32 字节密钥，编码为 64 个十六进制字符。备份授权范围应覆盖整个凭据目录。

登录频控按上海日期统计，同一配置根目录内默认每账号每天最多三次完整登录，所有账号合计六次。已有会话仍可用于只读查询。`auth import-token --from-stdin` 和 `auth import-jw --from-stdin` 从标准输入读取一行，可配合密码管理器管道使用。把明文凭据直接写在命令行会暴露给 shell 历史和进程检查工具。

## 查寝

`SWU_PROBE_ONLY=1` 或兼容变量 `SWUDK_PROBE_ONLY=1` 会使 `checkin run` 以退出码 2 结束。实际提交使用本人当前位置，检查身份、当日任务、请假记录和校方范围核验，再最多提交一次。提交后最多回查四次；确认失败时请在办事大厅手工查看。遇到运行锁竞争，该命令仅向标准错误报告已有任务，退出码为 0，且标准输出为空。自动化程序应处理这一分支。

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
