"""Check raw counts before rounding. Fail closed on empty or missing reports."""

import json
from pathlib import Path
import sys
from xml.etree import ElementTree as ET


def gate(name, hit, total, unit="lines"):
    print(
        f"{name}: {hit}/{total} {unit} ({100 * hit / total:.2f}%)"
        if total
        else f"{name}: empty report"
    )
    if not total or hit * 100 < total * 95:
        raise SystemExit(f"{name} coverage below 95%")


if __name__ == "__main__":
    name, filename = sys.argv[1:]
    if name == "jdbc":
        counter = ET.parse(filename).find('./counter[@type="LINE"]')
        hit = int(counter.attrib["covered"])
        gate(name, hit, hit + int(counter.attrib["missed"]))
    elif name == "csharp":
        classes = ET.parse(filename).findall('.//package[@name="Playback"]//class')
        lines = {}
        for cls in classes:
            for line in cls.findall("./lines/line"):
                key = (cls.attrib["filename"], line.attrib["number"])
                lines[key] = lines.get(key, False) or int(line.attrib["hits"]) > 0
        gate(name, sum(lines.values()), len(lines))
    elif name == "go":
        total = hit = 0
        for line in Path(filename).read_text().splitlines()[1:]:
            _, count, visits = line.rsplit(" ", 2)
            total += int(count)
            if int(visits):
                hit += int(count)
        gate(name, hit, total, "statements")
    else:
        report = json.loads(Path(filename).read_text())
        for path in sys.argv[1].split(","):
            counts = next(
                f["summary"]["lines"]
                for f in report["data"][0]["files"]
                if f["filename"].endswith("/" + path)
            )
            gate(path, counts["covered"], counts["count"])
