# 达梦 SQL 日志回放

[使用文档](https://guangl.github.io/dm-database-playback/) · [配置示例](replay.example.toml) · [更新日志](CHANGELOG.md) · [Apache License 2.0](LICENSE)

<!-- ANCHOR: guide -->

`playback` 是 `dameng-cli` 插件。Rust 控制端只读打开已导入日志的 DuckDB，按顺序把 SQL 交给配置选中的执行器。默认每次启动建立一个目标会话，同一条 SQL 出现几次就执行几次。执行器收到数据库响应后才确认该条记录，控制端随后发送下一条。

## 从 JDBC 开始

准备 dameng-cli v0.2.4、PATH 中的 `duckdb` CLI、JDK 17 或更新版本、业务使用的 JDBC JAR，以及可用于回放的达梦目标库。在目标库执行 DDL 和 DML 会产生真实变更。

```sh
dm install --release guangl/dm-database-playback --tag v0.1.0
dm show @guangl/playback
dm playback --init replay.toml
```

在 `replay.toml` 填写源数据库路径、导入表名和驱动路径。配置文件中的相对路径以配置文件所在目录为基准。JDBC 示例可以使用以下目标设置，分别从环境读取连接地址和凭据：

```toml
[target]
connection_env = "DM_REPLAY_CONNECTION"
user_env = "DM_REPLAY_USER"
password_env = "DM_REPLAY_PASSWORD"
```

在当前进程环境中设置这三个变量，连接地址形如 `jdbc:dm://127.0.0.1:5236`。随后运行：

```sh
dm playback --list-interfaces
dm playback --config replay.toml
```

也可直接调用 `target/release/playback --config replay.toml`。启动成功会向 stderr 输出驱动信息，正常完成向 stdout 输出执行记录数。加载、连接或执行失败返回非零状态。中断后已执行的操作可能已提交，程序不会自动重试。

从源码安装时运行 `cargo build --release --locked` 和 `dm install ./target/release/playback`。平台、执行器包、命令补全及故障处理见[安装与发布指南](https://guangl.github.io/dm-database-playback/install.html)。

## DuckDB 输入与回放语义

`[source]` 需要 `database` 和 `table`（支持 `schema.table`）。SQL 列默认叫 `sql`。普通导入表默认按 DuckDB `rowid` 排序。若需要还原原始执行顺序，配置唯一的排序键，如 `order_by = ["event_time", "sequence_number"]`。视图需提供自己的排序列。每条执行记录独立回放，支持换行、中文和重复记录。SQL 为 NULL、非文本、空字符串、只含空白字符或含 NUL 字节时，回放会在该行停止。二进制绑定参数可以包含零字节。

回放 sqllog2db 原始 Parquet 时，保留 `sql`、`tag`、`ep`、`sess_id`、`trx_id`、`statement` 和无标签的 `PARAMS(SEQNO, TYPE, DATA)` 记录。控制端按源顺序更新同一 EP、会话、事务和语句的绑定，执行器通过驱动绑定 `?` 或 `:1`、`:2` 等占位符。同一关联键下连续多条 PARAMS 对应一条批量执行记录时，按顺序执行每组参数，保留重复组，并分别统计执行记录数和实际执行次数。多个原始日志分别导出并导入同一张表时，在导入阶段保留原始日志标识列，并设置 `source.file_column`，避免不同文件重用会话和语句编号时串用参数。单文件默认无需配置。

### 预检、会话与回放报告

`dm playback --config replay.toml --check` 离线读取 DuckDB，检查排序键唯一性、参数关联和批次大小，报告源会话数、执行记录数以及展开后的执行次数。遇到首个错误会输出输入位置，退出码为 1。预检无需驱动文件或目标凭据，SQL 方言和目标表结构由实际执行验证。与 `--report check.jsonl` 合用时，预检扫描到输入末尾，记录各处输入错误及受影响的执行组；存在错误时退出码仍为 1。完整预检会保留异常 PARAMS 的组号和输入行号，防止后续执行沿用旧参数。只有报告末行出现 `check_finished` 才表示扫描结束，请同时检查 `input_errors`。

达梦日志省略大字段内容时，BLOB、IMAGE 绑定为 0 字节，CLOB、NCLOB、TEXT 绑定为空字符串。预检统计发生替代的参数个数。日志明确记录的 NULL 仍绑定为 SQL NULL。需要找出省略位置时，设置 `source.omitted_lob = "error"` 并运行完整离线检查。

默认 `replay.session_mode = "single"`。设置为 `"source"` 后，每个（源文件、EP、sess_id）使用独立目标连接，所有 SQL 仍按日志顺序一次执行一组。此模式要求每行都有会话编号，所有打开的连接保留至本次回放结束。若一条 SQL 等待另一源会话稍后才会释放的锁，串行回放会等待，可用单条超时限定等待时间。七个执行器逐条识别执行记录的 `trx_id`（也接受 `trxid` 列）。数值 0 表示每组参数执行后自动提交，非零表示手动事务。COMMIT、ROLLBACK 作用于已有事务，因此即使 ROLLBACK 行的事务号为 0，也会先回滚。遇到事务号为 0 的 SAVEPOINT、ROLLBACK TO 或 RELEASE 时，执行器保留当前提交模式，将语句交给驱动。行注释末尾单独出现的回车会转为换行，字符串及带引号的标识符中的回车保持原样。缺失或非数字标识不指定提交模式。JDBC 的 `replay.auto_commit` 只设置连接初值，日志中的事务号优先。多会话日志请使用 `source` 模式，避免把不同源会话的提交、回滚应用到同一连接。

达梦可能以内部非零事务号记录 PARAMS，然后以 0 记录同一语句的执行完成。控制器优先使用同键待用参数，否则在相同文件、EP、会话、语句下查找唯一一组有待用参数的事务；出现多个候选时停止并报告歧义。预检分别统计自动提交、手动事务及事务号未指定的执行记录，JSONL 提供原始事务号及 `source_auto_commit`。

`dm playback --config replay.toml --report run.jsonl` 在当前目录新建 JSON Lines 报告。每组执行记录含源文件标识、EP、会话、输入行、排序键、批次组号和耗时。最后一条 `acknowledged` 给出最后收到驱动确认的位置；事务最终是否提交取决于随后的提交或回滚。`unknown` 表示目标端结果待核实。进程被强制终止时，只有 `dispatching` 的组也按结果未知处理。仅有 `completed` 终态表示整次成功。报告路径必须尚未存在。

配置 `replay.connect_timeout_ms` 可限定执行器启动及关闭时间，`replay.statement_timeout_ms` 限定发送一组并等待确认的时间。两者均为正整数毫秒，省略时沿用无限等待。超时后停止回放，无自动重试。

## 选择执行器

`[executor].interface` 唯一决定执行器。改配置并重启即可切换兼容版本。驱动本身和原生依赖由运行环境提供。以下字段位于 `[executor]`；目标值均从 `[target].connection_env` 指定的环境变量读取。

| interface | 驱动配置 | 目标值 |
| --- | --- | --- |
| `jdbc` | `driver_path` 指向 JAR，`runtime` 可指定 java。旧 JAR 可用 `provider_type` 指定 JDBC 驱动类 | JDBC URL，支持独立的 `user_env`、`password_env` |
| `python` | `runtime` 指向虚拟环境的 python，`module` 默认 dmPython。可用 `driver_path` 指定模块所在目录 | JSON 对象，键值原样传给 `connect(**options)` |
| `nodejs` | `driver_path` 指向安装 CommonJS 驱动的 npm 项目目录，`module` 默认 dmdb。也可直接指定入口文件，纯 ESM 包使用此方式 | JSON 对象，传给 `getConnection(options)` |
| `csharp` | `runner_path` 指向构建的 Playback.dll；`driver_path` 指向 provider DLL，`provider_type` 指定其 DbConnection 类型；`runtime` 可指定 dotnet | ADO.NET 连接串 |
| `go` | `runner_path` 指向 Go 执行器，`driver_path` 指向与其匹配的 Go 插件 | 达梦 Go 驱动 DSN |
| `odbc` | `runner_path` 指向 C 程序 playback-odbc。用 `driver_path` 指定驱动文件或用 `dsn` 指定已注册的数据源 | 其余 ODBC 连接属性，如 `UID=...;PWD=...`。若选择字段均省略，提供完整 ODBC 连接串 |
| `dpi` | `runner_path` 指向 C 程序 playback-dpi，`driver_path` 指向 DPI 动态库；连接使用 UTF-8 传输 SQL 和字符参数 | 服务器地址，如 `127.0.0.1:5236`，另须配置 `target.user_env` 和 `target.password_env` |

### C 执行器

ODBC 使用系统驱动管理器和 `SQLDriverConnect`。DPI 使用 SDK 头文件声明的函数签名，在启动时从指定动态库解析函数。两个执行器各自使用一条原生连接，无需 Python。

```sh
# 安装 ODBC 开发头文件和驱动管理器后构建 ODBC
cmake -S executors/native -B target/native
cmake --build target/native

# 仅构建 DPI，使用与目标动态库兼容的达梦 SDK 头文件及 GCC 或 Clang
cmake -S executors/native -B target/dpi -DBUILD_ODBC=OFF -DBUILD_DPI=ON -DDPI_INCLUDE_DIR=/path/to/dm/include
cmake --build target/dpi
```

示例（将路径替换为本机文件）：

```toml
[executor]
interface = "dpi"
runner_path = "./target/dpi/playback-dpi"
driver_path = "/opt/dmdbms/bin/libdmdpi.so"
```

### Go 和 C# 执行器

Go 插件需要支持 `plugin` 的系统，以及与执行器一致的 Go 工具链、构建参数和共有依赖。以下命令在仓库根目录执行，驱动源目录需要包含 `go.mod`，且包在导入时向 `database/sql` 注册名称 `dm`。版本参数用于报告，请填写实际业务驱动版本。

```sh
(cd executors/go && go build -o ../../target/playback-go .)
sh executors/go/adapter/build.sh /path/to/business/go-driver 1.0.0 target/dm-driver.so
dotnet publish executors/csharp/Playback.csproj -c Release -o target/playback-csharp
```

C# 使用 .NET 8。将 provider 及其托管、原生依赖按其发布目录部署；复杂依赖可提供与 provider 同名的 `.deps.json`。JDBC、Python 和 Node.js 的执行器源代码随控制端嵌入发布。

## 控制端结构与扩展

Rust 控制端使用 clap 解析命令行，Tokio 管理 DuckDB 和执行器子进程的异步管道。每次只发送一条 SQL，收到确认后再发送下一条。可以用 `RUST_LOG=playback=debug dm playback --config replay.toml` 查看执行器选择和驱动加载日志；控制端通过 stderr 写日志，stdout 保留命令结果。命令行参数错误退出码为 2，回放失败为 1。

| 要修改的行为 | 代码位置 |
| --- | --- |
| CLI 参数、插件元数据 | `src/cli.rs` |
| TOML 字段和相对路径 | `src/config.rs` |
| 源会话标识和报告位置 | `src/record.rs` |
| DuckDB 只读查询、排序和子进程 | `src/source/duckdb.rs` |
| 输入校验、PARAMS 与执行记录的关联 | `src/source.rs`、`src/bindings/mod.rs` |
| 参数解析、SQL 占位符与事务识别、请求编码 | `src/bindings/{params,sql,frame}.rs` |
| 离线预检统计、实际回放和逐组确认 | `src/check.rs`、`src/replay.rs` |
| 预检和回放的 JSONL 事件 | `src/report.rs` |
| 会话复用、超时和执行器协议 | `src/executor/{mod,session}.rs` |
| 执行器启动命令和环境变量 | `src/executor/{launch,environment}.rs` |
| 业务驱动的加载与调用 | `executors/<interface>/`，DPI 与 ODBC 共用 `executors/native/` |

预检和回放通过同一个输入流关联参数并校验批次。预检只统计每条记录的参数组数。回放根据目标接口逐组编码请求，收到一次 `OK` 才增加一次执行计数，整批确认后才增加一条记录。每个目标连接单独跟踪事务模式。

新增接口时，在 `executors/<interface>/` 实现驱动加载和执行循环。在 `config::Interface` 中注册配置值后，`--list-interfaces` 会自动列出它。在 `launch.rs` 的枚举匹配中配置启动方式；特殊连接参数集中放入 `environment.rs`。

执行器连接成功后向 stdout 写一行 `READY <驱动信息>`。新版执行器接受可选模式前缀 `A:`（自动提交）、`M:`（手动事务）、`C:`（提交）、`R:`（回滚）。使用事务标识时，请将外部执行器与控制器一起更新。前缀后的首字段是十六进制编码的 UTF-8 SQL，后续字段以制表符分隔，按驱动的位置顺序绑定。`S` 加 UTF-8 十六进制表示字符串，`B` 加十六进制表示字节，`N` 表示 SQL NULL。无参数时只有首字段。执行器先解码 SQL 和全部参数，再切换事务模式，避免错误的参数帧触发自动提交。每次执行成功后只写一行 `OK` 并刷新输出。就绪和确认消息均须以换行符结束，最后一组确认后不得再向 stdout 写入其他内容。错误诊断写入 stderr 并以非零状态退出；正常读到 EOF 后释放连接。接入后，在 `tests/executor.rs` 验证配置分派，在 `tests/coverage/` 加入执行器的回放与覆盖率检查。

## 开发验证

`cargo test --locked` 通过 DuckDB CLI、Python sqlite3 和临时数据库验证回放顺序、重复记录与故障处理。执行 `cargo fmt --check` 和 `cargo clippy --all-targets --locked -- -D warnings` 检查 Rust 代码。上线前用对应业务驱动和目标达梦版本回放一组代表性 SQL。

真实 DM8 的 JDBC 双版本验收使用独立测试库及具备建表权限的测试账号。设置 `DM_REPLAY_CONNECTION`、`DM_REPLAY_USER` 和 `DM_REPLAY_PASSWORD`，确保 JDK 17+ 和 DuckDB CLI 在 PATH 中，然后运行：

```sh
cargo build --locked
python3 tests/dm8/jdbc.py target/debug/playback /path/to/driver-v1.jar /path/to/driver-v2.jar
```

该测试为每个版本新建随机命名的表，验证缺驱动失败、事务隔离、重复批次、NULL 和二进制绑定，并通过另一条连接读取实际版本与最终数据，然后删除测试表。

验证 DPI 中文绑定时，将 `PLAYBACK_DRIVER`、`PLAYBACK_CONNECTION`、`PLAYBACK_USER` 和 `PLAYBACK_PASSWORD` 指向测试库，运行 `python3 tests/dm8/dpi_charset.py /path/to/playback-dpi`。测试会在 PG_UTF8 和 PG_GBK 两种客户端配置下分别绑定中文、写入中文 SQL 字面量，并从独立连接校验结果后删除测试表。

### 95% 覆盖率门槛

PR 和 `main` 都运行覆盖率检查。Rust 控制端、JDBC、Python、Node.js、C# 各自至少覆盖 95% 的生产代码可执行行；Go 执行器使用工具链原生的语句覆盖率。Linux 原生测试分别检查 ODBC、DPI 和共享 C 协议实现的行覆盖率。任一项低于 95% 即失败。

本地运行控制端检查：

```sh
rustup component add llvm-tools-preview
cargo install --locked cargo-llvm-cov --version 0.8.7
cargo llvm-cov --locked --summary-only --fail-under-lines 95
```

执行器的测量入口位于 `tests/coverage/`，依赖安装命令见 `.github/workflows/coverage.yml`。测试使用临时数据库和兼容协议的测试驱动；覆盖率衡量回放代码的执行情况，业务驱动与真实达梦数据库的兼容性需单独验证。

<!-- ANCHOR_END: guide -->
