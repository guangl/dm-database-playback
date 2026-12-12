"""Install pinned CI tools and test the release binary through the dm manager."""
import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tarfile
from tempfile import TemporaryDirectory

# DuckDB CLI v2.0.1 archive name, archive checksum, dm v0.2.4 checksum.
PLATFORMS = {
    "x86_64-unknown-linux-gnu": ("linux-amd64", "b676268be4d39e4e41a904442c9796c9914e645cc085c7505f048f2c992b5eca", "478f10c77c27a5ee312d6e1418c8e6214344a799ad2ba3c92944dc1cc64d73de"),
    "aarch64-unknown-linux-gnu": ("linux-arm64", "84e37891fcc45c887e30220f51a4914995cd8174139e87f8efd311ac83c956a7", "e83f3d741861d9305d9ed9999f93fc41bc0318b492db8b0148eb3d070ee48e02"),
    "aarch64-apple-darwin": ("osx-arm64", "7809dc1ea9215db53f76bdd539e38186c2310b6a3b5800581bf65876048556aa", "f14f943681dcf1db0156428ef801eb502997c35ecbb61eadb8b5f8888192f81a"),
    "x86_64-pc-windows-msvc": ("windows-amd64", "8e40d1e9c53dfd70dd671c1f886506211bd054272e7eed35e8aa979ad7bcc9b7", "8121dad039e5aa0edc87e60161fd22c21d0838c0b9918c855f141af5b52bffcb"),
}


def download(url, output, checksum):
    subprocess.run(["curl", "--fail", "--location", "--retry", "3", "--silent", "--show-error", url, "-o", output], check=True)
    if hashlib.sha256(output.read_bytes()).hexdigest() != checksum:
        raise ValueError(f"Checksum mismatch for {output.name}")


def check_plugin(dm, binary, root):
    """Compare direct and installed playback outside the checkout with a local SQLite target."""
    binary = binary.resolve()
    subprocess.run([*dm, "install", binary], check=True)
    subprocess.run([*dm, "show", "@guangl/playback"], check=True)
    subprocess.run([*dm, "playback", "--init", root / "example.toml"], check=True)
    subprocess.run([*dm, "playback", "--list-interfaces"], check=True)

    config = root / "replay.toml"
    config.write_text(
        """[source]
database = "input.duckdb"
table = "events"
order_by = ["seq"]
[executor]
interface = "python"
module = "sqlite3"
[target]
connection_env = "PLAYBACK_TEST_TARGET"
""",
        encoding="utf-8",
    )
    env = {**os.environ, "PLAYBACK_TEST_TARGET": '{"database":":memory:"}'}

    def compare(expected_code, expected_output, *flags):
        def invoke(*cmd):
            return subprocess.run(
                [*cmd, "--config", config.name, *flags],
                cwd=root,
                env=env,
                capture_output=True,
                text=True,
                timeout=60,
            )

        direct = invoke(binary)
        plugin = invoke(*dm, "playback")
        if direct.returncode != expected_code or plugin.returncode != expected_code:
            raise AssertionError((direct, plugin))
        if direct.stdout != plugin.stdout:
            raise AssertionError((direct, plugin))
        if expected_output is not None and direct.stdout.strip() != expected_output:
            raise AssertionError(direct)

    def source(sql):
        subprocess.run(["duckdb", root / "input.duckdb", "-c", sql], check=True)

    source("""CREATE TABLE events AS SELECT * FROM (VALUES
        (1,'create table t(v int)'), (2,'insert into t values(7)'),
        (3,'insert into t values(7)'), (4,'create table counts(n int check(n=2))'),
        (5,'insert into counts select count(*) from t')) e(seq,sql)""")
    compare(0, "completed: 5 records")
    compare(0, None, "--check")
    source("INSERT INTO events VALUES (6, NULL)")
    compare(1, "")
    compare(1, "", "--check")


def main(target):
    platform, archive_hash, manager_hash = PLATFORMS[target]
    suffix = ".exe" if os.name == "nt" else ""
    with TemporaryDirectory() as tmp:
        root = Path(tmp)
        archive = root / "duckdb.tar.gz"
        download(f"https://github.com/duckdb/duckdb/releases/download/v2.0.1/duckdb-cli-{platform}.tar.gz", archive, archive_hash)
        with tarfile.open(archive) as bundle:
            entry, = [item for item in bundle if item.isfile() and Path(item.name).name == "duckdb" + suffix]
            duckdb = root / ("duckdb" + suffix)
            duckdb.write_bytes(bundle.extractfile(entry).read())
            duckdb.chmod(0o755)
        manager = root / ("dm" + suffix)
        download(f"https://github.com/guangl/dameng-cli/releases/download/v0.2.4/dm-{target}{suffix}", manager, manager_hash)
        manager.chmod(0o755)
        os.environ["PATH"] = os.pathsep.join([tmp, os.environ["PATH"]])
        subprocess.run(["cargo", "test", "--locked", "--release"], check=True)
        dm = [manager, "--home", root / "home"]
        binary = Path("target/release") / ("playback" + suffix)
        check_plugin(dm, binary, root)


if __name__ == "__main__":
    main(sys.argv[1])
