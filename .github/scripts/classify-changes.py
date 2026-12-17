#!/usr/bin/env python3
"""Report the Web, Rust, Docker, and release checks required by a GitHub event."""

import json
import os
import subprocess
import sys
from pathlib import Path

DOC_CONTRACT_PATHS = {
    "skills/myrlet/references/cli.md",
    "docs/architecture/storage.md",
}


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


def classify(paths, event=None):
    if not paths:
        print("No usable diff. Running full checks.", file=sys.stderr)
        return True, True, True, True, True

    web = rust = docker = doc_contract = binary = False

    for path in paths:
        if path in DOC_CONTRACT_PATHS:
            doc_contract = True
            continue

        if path == ".github/workflows/pages.yml":
            continue

        if path.startswith(("docs/", "site/", "skills/", "assets/")) or path.endswith(".md"):
            continue

        if path.startswith("apps/web/"):
            # The Hub embeds the Web bundle, so frontend changes affect shipped binaries.
            web = binary = docker = True
            if path.startswith("apps/web/src/test/fixtures/protocol/"):
                rust = True
            continue

        if (
            path.startswith(("apps/", "crates/", ".cargo/"))
            or path in {"Cargo.toml", "Cargo.lock", "rust-toolchain", "rust-toolchain.toml"}
        ):
            rust = binary = docker = True
            continue

        if path in {"Dockerfile", ".dockerignore"} or path.startswith("docker/"):
            docker = True
            continue

        if path.startswith((".github/workflows/", ".github/scripts/")):
            # Workflow and routing changes exercise the complete pipeline.
            web = rust = docker = doc_contract = binary = True
            continue

        # Unknown inputs fail closed: never silently skip a relevant check.
        web = rust = docker = doc_contract = binary = True

    return web, rust, docker, doc_contract, binary


def classify_event(event, payload, ref_type=None):
    if event == "push" and ref_type == "tag":
        # Version tags publish multi-arch images, not the rolling Edge binaries.
        return False, False, True, False, True
    if event == "workflow_dispatch":
        return True, True, True, True, True
    return classify(changed_paths(event, payload), event)


def main():
    event = os.environ["GITHUB_EVENT_NAME"]
    payload = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_bytes())
    checks = classify_event(event, payload, os.environ.get("GITHUB_REF_TYPE"))
    for name, enabled in zip(("web", "rust", "docker", "doc_contract", "binary"), checks):
        print(f"{name}={str(enabled).lower()}")


if __name__ == "__main__":
    main()
