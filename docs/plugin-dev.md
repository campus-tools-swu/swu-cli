# 编写 swu 插件

将可执行文件命名为 `swu-hello`，Windows 下使用 `swu-hello.exe`。运行 `swu hello --ping` 时，父进程将 `--ping` 原样传给插件。内置命令优先；外部命令名可使用 ASCII 字母、数字和连字符。

程序先在配置目录的 `plugins` 子目录中查找插件，再依次查找 PATH 中的绝对目录。Unix 脚本需要可执行位和有效的 shebang。使用脚本时请指定解释器的绝对路径，插件进程的环境会重新建立。

| 变量 | 内容 |
| --- | --- |
| `SWU_CLI_BIN` | 当前 swu 可执行文件的绝对路径 |
| `SWU_ACCOUNT` | 所选账号配置名 |
| `SWU_JSON` | 用户选择 JSON 时为 `1`，否则为 `0` |
| `SWU_CONFIG_DIR` | 当前配置目录 |

例如，下面的 POSIX 插件通过内置只读命令查询会话缓存状态。它只接受一个参数，沿用用户选定的配置和输出格式。

```sh
#!/bin/sh
[ "$#" -eq 1 ] && [ "$1" = "--ping" ] || exit 2
if [ "$SWU_JSON" = 1 ]; then
  exec "$SWU_CLI_BIN" --account "$SWU_ACCOUNT" --json auth status
fi
exec "$SWU_CLI_BIN" --account "$SWU_ACCOUNT" auth status
```

保存为 `swu-hello` 后执行 `chmod 700 swu-hello`，再放入插件目录。用 `swu --json hello --ping` 测试。标准输入、输出、错误和插件退出码直接传递给调用者；插件自行负责其输出格式。

插件以当前操作系统用户身份运行，可以访问该用户有权读取的文件和网络。只安装你信任的插件，确认配置目录和 PATH 搜索目录的写权限。通过 `SWU_CLI_BIN` 调用现成命令即可复用已保存的会话。
