# 安装、诊断与发布

## 安装与升级

安装 dameng-cli v0.2.4 后，在 Linux x86_64、Linux ARM64、Apple Silicon 或 Windows x64 上运行：

```sh
dm install --release guangl/dm-database-playback --tag v0.1.0
dm show @guangl/playback
dm playback --init replay.toml
dm playback --config replay.toml
```

省略 `--tag` 可安装最新 Release。管理器会选择本机二进制并校验摘要。用 `dm upgrade playback` 跟踪此来源，用 `dm remove playback` 卸载。独立使用时，可直接下载对应的 playback 文件，核对同版 SHA256SUMS，Unix 上执行 `chmod +x`。

JDBC、Python、Node.js 的执行器已嵌入控制端。请准备本机运行时、DuckDB CLI 和业务驱动。使用 ODBC、C# 或 Go 时，从同一 Release 下载 `executors_<target>_bundle.zip`，解压到固定目录，将 `runner_path` 指向对应程序或 `csharp/Playback.dll`。保留 DLL 旁的运行时配置文件。Unix 上如解压器未保留权限，需对执行器运行 `chmod +x`。macOS ODBC 使用 Homebrew unixODBC，Linux 需要 unixODBC 运行库。Go 插件需使用 go-version.txt 记录的工具链和匹配的共享依赖；Windows 上请选择其他接口。DPI 执行器需配合业务使用的达梦 SDK 头文件构建，具体命令见使用指南。

## 补全与排错

独立命令支持 Bash、Zsh、Fish、Elvish 和 PowerShell，例如 `playback --completion bash > playback.bash` 后执行 `source playback.bash`。生成示例配置时，`--init` 会保留同名已有文件。

```sh
dm playback --config replay.toml --log-level debug --log-file replay.log
```

控制端记录驱动身份和失败阶段；数据库或执行器的原始诊断输出到 stderr。退出码 0 表示完成，1 表示运行失败，2 表示参数错误。遇到系统找不到文件或权限错误，按报错阶段核对配置路径、DuckDB CLI、执行器路径和可执行权限。遇到 JDBC 错误，结合 SQLState 和厂商错误码排查。中断后请先核对已确认记录数与实际提交状态，再决定从哪条 SQL 继续。

## 维护者发布流程

1. 同步 Cargo.toml 和 dm-plugin.toml 的版本，更新 CHANGELOG.md、示例和测试。运行 `cargo fmt --check`、`cargo clippy --locked --all-targets -- -D warnings`、`cargo package --locked`。
2. 提交 PR，确认七项 95% 覆盖率门槛、文档、四平台构建及安装测试通过，合并到 main。
3. 在合并提交打对应的 v 标签并推送。Release binaries 工作流重新测试并发布四个控制端、四个执行器包和 SHA256SUMS。用新的 dm 安装目录下载该标签并回放测试数据。
4. crates.io 使用独立的 Publish crate 手动工作流，需对应的 crate-v 标签及 CARGO_REGISTRY_TOKEN。
