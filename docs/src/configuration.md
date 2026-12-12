# 回放配置

将示例保存为 `replay.toml`，根据业务环境填写 DuckDB 数据库、表名和驱动路径。相对路径以配置文件所在目录为基准。运行命令为 `dm playback --config replay.toml`。

```toml
{{#include ../../replay.example.toml}}
```

[下载 replay.example.toml](replay.example.toml)

## 参数回放

从 sqllog2db 导出原始记录时，保留无标签的 PARAMS 行和后续执行行，以及 `sess_id`、`trx_id`、`statement`、`tag`、`sql` 列。日志里的 `trxid` 在 Parquet 中名为 `trx_id`。保留 `ep` 列可隔离不同 EP 上相同的编号。可以直接使用默认导出的原始 SQL。仅保留执行标签的过滤会丢失原始绑定。配置 `order_by` 时，应能唯一还原参数更新和执行的先后顺序。

例如，同一 EP、会话、事务和语句依次出现以下四条记录时，目标表会写入两行，值分别为 7 和 9。
```text
PARAMS(SEQNO, TYPE, DATA)={(0, INTEGER, 7)}
INSERT INTO t(id) VALUES (?)
PARAMS(SEQNO, TYPE, DATA)={(0, INTEGER, 9)}
INSERT INTO t(id) VALUES (?)
```

同一关联键连续记录多组 PARAMS，随后只有一条批量执行记录时，每条 PARAMS 是一组完整参数。例如下面的一条 INSERT 会依次写入 7、9、7 三行。

```text
PARAMS(SEQNO, TYPE, DATA)={(0, INTEGER, 7)}
PARAMS(SEQNO, TYPE, DATA)={(0, INTEGER, 9)}
PARAMS(SEQNO, TYPE, DATA)={(0, INTEGER, 7)}
INSERT INTO t(id) VALUES (?)
```

控制器先检查整批各组的参数数量，再在同一连接逐组执行并等待确认。不同关联键的参数分别积累。下一条带占位符的执行记录使用新积累的参数组；没有新参数时沿用上次最后一组。完成输出分别报告执行记录数和实际执行次数。组内数据库错误会停止后续回放，并报告失败组号和已确认执行次数。提交行为取决于目标连接的事务设置，自动提交下较早成功的组可能已提交。

`SEQNO` 从 0 开始，SQL 中的编号占位符从 `:1` 开始，可重复引用。文本、二进制和 NULL 分别通过驱动绑定。数值和日期时间使用绑定的文本和目标 SQL 类型转换，十进制数保留原始精度。十六进制二进制数据使用 `0x` 前缀。手动事务按事务号关联参数。完成记录的事务号为 0 时，可以消费同一文件、EP、会话和语句下唯一内部事务的待用参数。缺少事务 ID、参数缺失、序号不完整、类型不支持或普通二进制参数缺失时，回放停止并报告输入行与已确认记录数。

默认一张输入表对应一个原始日志的绑定范围。合并多个日志时，在导入时为每行保留原始日志标识，并将 `file_column` 指向该列。sqllog2db 默认字段不包含原始文件名，已合并且没有文件边界的数据应按原始日志重新导出。外部 Go、C#、ODBC、DPI 执行器应与支持参数的控制端使用同版构建。

### 从原始跟踪日志选择输入

若 Parquet 同时包含 ORA、完成标签、PARAMS 和引擎诊断，导入时按原文件行号保序。以下视图适用于含这些标签的日志，选择成功完成的 SQL 和客户端事务结束消息。同一次执行的 ORA 文本、内部 TRX 消息和错误记录不参与此视图。同一语句可先产生无执行指标的准备记录，再产生带 exec_id 的执行结果。此视图适用于完成记录带 exec_id 的源格式。使用前请核对业务日志的标签和执行指标。

```sql
CREATE VIEW replay_events AS
SELECT file_row_number AS seq, ep, sess_id, trx_id, statement, tag,
       CASE trim(sql) WHEN 'MSG: COMMIT' THEN 'COMMIT'
                      WHEN 'MSG: ROLLBACK' THEN 'ROLLBACK'
                      ELSE sql END AS sql
FROM read_parquet('sqllog.parquet', file_row_number = true)
WHERE (tag IN ('SEL', 'INS', 'UPD', 'DEL', 'DDL') AND exec_id IS NOT NULL)
   OR (tag IS NULL AND (starts_with(trim(sql), 'PARAMS(')
                        OR trim(sql) IN ('MSG: COMMIT', 'MSG: ROLLBACK')));
```

将 `source.table` 设置为 `replay_events`，设置 `order_by = ["seq"]` 和 `replay.session_mode = "source"` 后先运行 `--check`。默认的 `omitted_lob = "empty"` 将省略的二进制大字段绑定为零字节、字符大字段绑定为空字符串；明确记录的 NULL、十六进制字节及文本保留原值。要清点省略位置，将 `source.omitted_lob` 设为 `"error"`，运行 `--check --report check.jsonl`。报告记录 PARAMS 的源排序键、从 0 开始的 SEQNO 和类型，以及下游执行组引用的输入行号。报错参数组会阻止依赖它的执行通过预检。

完整预检会逐行报告 SQL 或标签的类型错误、空白 SQL、排序键冲突和参数错误。排序键包含 NaN 或 Infinity 等无法用 JSON 表示的值时，报告将 `sort_key` 记为 `null`，可按 `input_row` 定位。同一批次中，`unavailable_groups` 的每一项依次给出从 1 开始的执行组号和出错的 PARAMS 输入行号。预检遇到非法占位符时会结束当前批次，后续新参数从下一批开始统计。最后一行 `check_finished` 包含有效记录数、有效执行次数和错误总数。DuckDB 查询失败或中途退出时，请先排查源库和命令行错误，再重新生成报告。
