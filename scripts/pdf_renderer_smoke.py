#!/usr/bin/env python3
"""Conditional smoke test for the external css-resume PDF renderer."""

import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path


def skip(reason: str) -> int:
    print(f"SKIP: {reason}")
    return 0


def main() -> int:
    repo_root = Path(__file__).resolve().parent.parent
    fixture_path = repo_root / "api" / "tests" / "fixtures" / "resume_document.golden.json"
    renderer_value = os.environ.get("CSS_RESUME_RENDERER_PATH")
    if not renderer_value:
        return skip("CSS_RESUME_RENDERER_PATH is unset; pinned Chromium renderer is unavailable")

    renderer_path = Path(renderer_value).expanduser()
    if not renderer_path.is_file():
        return skip(f"CSS_RESUME_RENDERER_PATH does not name a file: {renderer_path}")

    try:
        fixture = json.loads(fixture_path.read_text(encoding="utf-8"))
        envelope = fixture["body"]
    except (OSError, json.JSONDecodeError, KeyError) as err:
        print(f"FAIL: cannot load schema-v2 fixture: {err}", file=sys.stderr)
        return 1

    with tempfile.TemporaryDirectory(prefix="pdf-renderer-smoke-") as temp_dir:
        temp_path = Path(temp_dir)
        input_path = temp_path / "input.json"
        output_path = temp_path / "output.pdf"
        input_path.write_text(json.dumps(envelope), encoding="utf-8")

        command = [
            "node",
            str(renderer_path),
            "--json",
            str(input_path),
            "--out",
            str(output_path),
        ]
        try:
            result = subprocess.run(command, capture_output=True, timeout=90, check=False)
        except FileNotFoundError:
            return skip("node is not installed or not on PATH")
        except subprocess.TimeoutExpired:
            print("FAIL: renderer smoke timed out after 90 seconds", file=sys.stderr)
            return 1

        if result.returncode == 69:
            return skip("renderer reported runtime unavailable with exit 69")
        if result.returncode != 0:
            stderr = result.stderr.decode("utf-8", errors="replace")[-2000:]
            print(f"FAIL: renderer exited {result.returncode}: {stderr}", file=sys.stderr)
            return 1

        try:
            pdf = output_path.read_bytes()
        except OSError as err:
            print(f"FAIL: renderer did not produce a readable output PDF: {err}", file=sys.stderr)
            return 1
        if not pdf:
            print("FAIL: renderer output PDF is empty", file=sys.stderr)
            return 1
        if not pdf.startswith(b"%PDF-"):
            print("FAIL: renderer output lacks %PDF- magic", file=sys.stderr)
            return 1

    print(f"PASS: renderer produced {len(pdf)} PDF bytes")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
