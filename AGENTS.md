# Repository Guidelines

## Rust Controller and Replay Workflow

Manually import Parquet from `dm-database-sqllog2db` into DuckDB. The Rust controller reads every execution record, including duplicates. Example executor configuration:

```toml
[executor]
interface = "jdbc"
driver_path = "./drivers/DmJdbcDriver.jar"
```

Use `interface` as the sole executor selector. The table below lists the configuration values. Resolve relative paths against the configuration file’s directory. Reject unknown interface values and missing artifacts before replay. The executor loads its driver, connects to Dameng, and reports its identity, source, and available version. Once ready, stream SQL and collect results. Mark interrupted runs incomplete.

## dameng-cli Integration

Package the controller as a standalone `playback` executable. Handle `--dameng-plugin-info` offline before reading configuration or starting executors. Emit API v1 metadata with ID `@guangl/playback`, command `playback`, name, description, and package version. Install with `dm install ./target/release/playback`. Verify `dm playback --config replay.toml` matches direct invocation, including exit status. Locate executors independently of the binary’s install directory.

## Project Structure

The Rust controller lives in `src/`. Follow one replay through `cli.rs`, `replay.rs`, `source.rs`, and `executor/session.rs`. Language-specific code lives in `executors/<interface>/`; the C executors share `executors/native/`. To add an interface, register it in `config::Interface`, build its command in `executor/launch.rs`, and extend `executor/environment.rs` for driver-specific configuration. Exercise its dispatch and protocol through the CLI. Include it in coverage CI and document its runtime requirements.

## Loading Business Drivers

Document package directories, module names, or ODBC registrations where applicable. Switch versions by editing the configuration and restarting.

| `interface` | Startup procedure |
| --- | --- |
| `jdbc` | Add the selected JAR to the classpath. Connect with `DriverManager.getConnection`. |
| `python` | Launch the selected virtual environment’s interpreter. Call `importlib.import_module(module_name).connect(...)`. |
| `nodejs` | For CommonJS, call `createRequire(absolutePackageJsonPath)(packageName)` in the versioned npm project. For ESM, import the entry’s file URL. |
| `csharp` | Load the provider DLL through `AssemblyLoadContext.LoadFromAssemblyPath`. Resolve dependencies with `AssemblyDependencyResolver`. |
| `dpi` | Open the vendor library with `dlopen` or `LoadLibraryW`. Resolve functions using matching SDK signatures. |
| `odbc` | Pass the version-specific registered driver name or DSN to `SQLDriverConnect`. |
| `go` | Package the pinned driver with `go build -buildmode=plugin` on supported platforms. Use `plugin.Open` and `Lookup`. Match toolchain and shared dependencies. |

## Development and Testing

Run `cargo fmt --check` and `cargo llvm-cov --locked --fail-under-lines 95` for the controller. Maintain 95% coverage independently for each executor. Go measures statements; other gates measure executable lines. Test each executor through the CLI with two driver versions and duplicate SQL. Verify actual versions, execution counts, and missing-driver failure before replay.

## Commits and Pull Requests

Use imperative subjects such as `Report JDBC startup failures`. Identify affected components, link related issues, and list checks run.
