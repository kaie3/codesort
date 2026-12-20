"""Build and test pinned PyPI sources before and after sorting, on temporary copies."""

import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
import xml.etree.ElementTree as ET

PROJECTS = [
    ("click", "8.3.1", "12ff4785d337a1bb490bb7e9c2b1ee5da3112e94a8622f26a6c77f5d2fc6842a"),
    ("more_itertools", "10.7.0", "9fddd5403be01a94b204faadcff459ec3568cf110265d3c54323e1e866ad29d3"),
]


def unpack(name, version, digest, dest):
    with urllib.request.urlopen(f"https://pypi.org/pypi/{name}/{version}/json") as response:
        files = json.load(response)["urls"]
    url = next(f["url"] for f in files if f["packagetype"] == "sdist")
    with urllib.request.urlopen(url) as response:
        data = response.read()
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"Unexpected source archive for {name}")
    with tarfile.open(fileobj=io.BytesIO(data)) as archive:
        archive.extractall(dest, filter="data")
    return dest / f"{name}-{version}"


def check(root, stage):
    env = dict(os.environ, PYTHONDONTWRITEBYTECODE="1",
               PYTHONPATH=os.pathsep.join(map(str, (root / "src", root))))
    out = root.parent / stage
    subprocess.run([sys.executable, "-m", "build", "--wheel", "--no-isolation",
                    "--outdir", out], cwd=root, env=env, check=True)
    report = out / "tests.xml"
    subprocess.run([sys.executable, "-m", "pytest", "-q", "tests", f"--junitxml={report}"],
                   cwd=root, env=env, check=True)
    results = sorted((t.get("classname"), t.get("name"), t.find("skipped") is not None)
                     for t in ET.parse(report).iter("testcase"))
    if not any(not skipped for _, _, skipped in results):
        raise RuntimeError("No tests ran")
    return results


def compare(binary, name, version, digest):
    with tempfile.TemporaryDirectory() as tmp:
        root = unpack(name, version, digest, Path(tmp))
        before = check(root, "before")
        # Keep upstream tests unchanged. Explicit paths still use project exclusions.
        sources = root / "src" / name if (root / "src").exists() else root / name
        changed = 0
        for path in sorted(sources.rglob("*.py")):
            original = path.read_bytes()
            subprocess.run([binary, path], cwd=root, check=True)
            if original != path.read_bytes():
                changed += 1
                subprocess.run([binary, "--check", path], cwd=root, check=True)
        if not changed:
            raise RuntimeError(f"No source transformations for {name}")
        if before != check(root, "after"):
            raise RuntimeError(f"Test cases or skips changed for {name}")
        print(f"{name} {version}: {changed} files changed, test outcomes match", flush=True)


if __name__ == "__main__":
    for project in PROJECTS:
        compare(Path(sys.argv[1]).resolve(strict=True), *project)
