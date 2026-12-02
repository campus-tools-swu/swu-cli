# 校验与打包

每个 GitHub Release 的 `SHA256SUMS` 列出六个二进制归档的 SHA-256。Windows 的 ZIP 根目录包含 `swu.exe`，macOS、Linux 的 tar.xz 内包含 `swu`。选择与设备匹配的一行即可。

| 系统 | Intel / AMD 64 位 | ARM64 |
| --- | --- | --- |
| Windows | `x86_64-pc-windows-msvc.zip` | `aarch64-pc-windows-msvc.zip` |
| macOS | `x86_64-apple-darwin.tar.xz` | `aarch64-apple-darwin.tar.xz` |
| Linux | `x86_64-unknown-linux-musl.tar.xz` | `aarch64-unknown-linux-musl.tar.xz` |

表中名称前均加 `swu-cli-`。在 PowerShell 中执行 `Get-FileHash -Algorithm SHA256 .\swu-cli-x86_64-pc-windows-msvc.zip`，核对清单中的对应值。Linux 可执行 `sha256sum swu-cli-x86_64-unknown-linux-musl.tar.xz`，macOS 可执行 `shasum -a 256 swu-cli-aarch64-apple-darwin.tar.xz`。

`swu-cli.rb` 是生成的 Homebrew formula，可放入自己 tap 的 `Formula/` 目录。`swu-cli.json` 是 Scoop manifest，含 64bit 和 arm64 的下载地址与哈希。Windows 在下载 manifest 后可执行 `scoop install .\swu-cli.json`。这些文件的 URL 都指向相同的版本标签。

## 维护者检查

工作流使用 cargo-dist 0.34.0。从仓库根目录执行以下只读规划和一致性检查。

```sh
dist plan
dist generate --check
```

可用 `dist build --artifacts=local --target=x86_64-pc-windows-msvc` 在匹配的主机上构建单平台归档。六个平台在 PR 上运行打包检查。发布工作流在匹配版本的 Git 标签上创建 GitHub Release；生成 Scoop manifest 前会根据各归档实际字节重算摘要，并与平台作业生成的校验值逐一核对。配置位于 [dist-workspace.toml](../dist-workspace.toml)，生成流程见 [release.yml](../.github/workflows/release.yml)。
