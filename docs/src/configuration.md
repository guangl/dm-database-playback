# 回放配置

将示例保存为 `replay.toml`，根据业务环境填写 DuckDB 数据库、表名和驱动路径。相对路径以配置文件所在目录为基准。运行命令为 `dm playback --config replay.toml`。

```toml
{{#include ../../replay.example.toml}}
```

[下载 replay.example.toml](replay.example.toml)

## 参数回放

从 sqllog2db 导出原始记录时，保留无标签的 PARAMS 行和后续执行行，以及 `sess_id`、`statement`、`tag`、`sql` 四列。可以直接使用默认导出的原始 SQL。仅保留执行标签的过滤会丢失原始绑定。配置 `order_by` 时，应能唯一还原参数更新和执行的先后顺序。

例如，同一会话和语句依次出现以下四条记录时，目标表会写入两行，值分别为 7 和 9。
```text
PARAMS(SEQNO, TYPE, DATA)={(0, INTEGER, 7)}
INSERT INTO t(id) VALUES (?)
PARAMS(SEQNO, TYPE, DATA)={(0, INTEGER, 9)}
INSERT INTO t(id) VALUES (?)
```

`SEQNO` 从 0 开始，SQL 中的编号占位符从 `:1` 开始，可重复引用。文本、二进制和 NULL 分别通过驱动绑定。数值和日期时间使用绑定的文本和目标 SQL 类型转换，十进制数保留原始精度。十六进制二进制数据使用 `0x` 前缀。参数缺失、序号不完整、类型不支持或二进制内容被日志省略时，回放停止并报告输入行与已确认记录数。

默认一张输入表对应一个原始日志的绑定范围。合并多个日志时，在导入时为每行保留原始日志标识，并将 `file_column` 指向该列。sqllog2db 默认字段不包含原始文件名，已合并且没有文件边界的数据应按原始日志重新导出。外部 Go、C#、ODBC、DPI 执行器应与支持参数的控制端使用同版构建。
