# 更新日志

## 0.1.0 · 2026-12-04

- 首次提供 `dm playback` 插件和独立运行的 Rust 控制端。以只读方式读取 DuckDB，按配置的排序列串行回放 SQL，保留重复记录。
- 支持 JDBC、Python、Node.js、C#、Go、ODBC 和 DPI 七个接口。ODBC 和 DPI 使用 C 执行器；兼容驱动版本可在启动时切换。
- 增加配置示例、驱动加载说明和 GitHub Pages 使用指南。CI 检查控制端、回放测试、公开依赖可构建的执行器入口及文档。
