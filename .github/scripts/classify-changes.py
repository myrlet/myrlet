#!/usr/bin/env python3
"""Report the Web, Rust and Docker checks required by a GitHub event."""

import json
import os
import subprocess
import sys
from pathlib import Path


def changed_paths(event, payload):
    if event == "pull_request":
        pr = payload.get("pull_request") or {}
        base = pr.get("base", {}).get("sha")
        head = pr.get("head", {}).get("sha")
        separator = "..."
    elif event == "push":
        base, head = payload.get("before"), payload.get("after")
        separator = ".."
    else:
        return []
    if not base or not head:
        return []
    diff = subprocess.run(
        ["git", "diff", "--no-renames", "--name-only", "-z", f"{base}{separator}{head}", "--"],
        stdout=subprocess.PIPE,
    )
    return os.fsdecode(diff.stdout).split("\0")[:-1] if diff.returncode == 0 else []


def classify(paths, event):
    if not paths:
        print("No usable diff. Running full checks.", file=sys.stderr)
        return True, True, True, True
    web = rust = doc_contract = False
    docker = event != "pull_request"
    for path in paths:
        if path.startswith("apps/web/"):
            web = docker = True
            # The shared protocol fixtures are asserted by the Rust
            # `crates/protocol/tests/web_contract.rs`, so a Web-only change to them
            # must still run the Rust checks. Other Web changes stay Web-only.
            if path.startswith("apps/web/src/test/fixtures/protocol/"):
                rust = True
        elif path in ("skills/myrlet/references/cli.md", "docs/architecture/storage.md"):
            # Rust contract tests read these documents: the CLI reference is compared
            # with the real `--help` output, and the storage table is checked against
            # the Progress and Result protocol constants.
            doc_contract = True
        elif path.startswith(("docs/", "site/", "skills/", "assets/")) or path == ".github/workflows/pages.yml":
            continue
        elif path.endswith(".md"):
            # These directories are Docker inputs even when the file is Markdown.
            docker |= path.startswith(("apps/", "crates/", "docker/", ".cargo/", "rust-toolchain"))
        else:
            web = rust = True  # Hub embeds the Web build.
            docker |= path != ".github/workflows/ci.yml"
    return web, rust, docker, doc_contract


def main():
    event = os.environ["GITHUB_EVENT_NAME"]
    payload = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_bytes())
    checks = classify(changed_paths(event, payload), event)
    for name, enabled in zip(("web", "rust", "docker", "doc_contract"), checks):
        print(f"{name}={str(enabled).lower()}")


if __name__ == "__main__":
    main()
