from pathlib import Path
import subprocess
import sys
import tempfile
from protocol import transactions, run, STATEMENTS
from sqlite_transactions import check_invalid_mode_change


def check(*cmd):
    subprocess.run(cmd, check=True)


with tempfile.TemporaryDirectory() as tmp:
    tmp = Path(tmp)
    for mode in ("odbc", "dpi"):
        worker = tmp / mode
        source = f"executors/{mode}/main.c"
        flags = ["-fprofile-instr-generate", "-fcoverage-mapping"]
        check(
            "clang",
            *flags,
            "-Itests/coverage/dpi",
            source,
            "executors/native/replay.c",
            *(["-lodbc"] if mode == "odbc" else ["-ldl"]),
            "-o",
            worker,
        )
        env = {"LLVM_PROFILE_FILE": str(tmp / f"{mode}-%p.profraw")}
        if mode == "dpi":
            lib = tmp / "libtestdpi.so"
            check(
                "clang",
                "-shared",
                "-fPIC",
                "-Itests/coverage/dpi",
                "tests/coverage/dpi/driver.c",
                "-lsqlite3",
                "-o",
                lib,
            )
            env.update(
                PLAYBACK_DRIVER=str(lib),
                PLAYBACK_CONNECTION="fixture",
                PLAYBACK_USER="user",
                PLAYBACK_PASSWORD="password",
            )
            run(
                [worker],
                env={**env, "PLAYBACK_DRIVER": str(lib) + ".missing"},
                error=".missing",
            )
        else:
            check_invalid_mode_change([worker], "odbc", env)
            env["PLAYBACK_CONNECTION"] = "Driver=SQLite3;Database=:memory:"
            run(
                [worker],
                env={**env, "PLAYBACK_CONNECTION": "DSN=missing"},
                error="SQLDriverConnect",
            )
        transactions([worker], env)
        run([worker], ["", ""], env, raw="M:" + "select 1".encode().hex() + "\nM:"
            + "select 2".encode().hex() + "\n")
        run([worker], STATEMENTS + ["select '" + "x" * 5000 + "'"], env)
        run([worker], ["invalid SQL"], env, error="returned")
        for frame in ("XX", "A:", "00", "61\t", "61\tN1", "61\tBf", "61" + "\tN" * 65536):
            run([worker], env=env, raw=frame + "\n", error="invalid SQL frame")
        profile = tmp / f"{mode}.profdata"
        check(
            "llvm-profdata",
            "merge",
            "-sparse",
            *tmp.glob(f"{mode}-*.profraw"),
            "-o",
            profile,
        )
        report = tmp / f"{mode}.json"
        with report.open("w") as out:
            subprocess.run(
                ["llvm-cov", "export", worker, f"-instr-profile={profile}"],
                stdout=out,
                check=True,
            )
        check(
            sys.executable,
            "tests/coverage/check.py",
            source + ",executors/native/replay.c",
            report,
        )
