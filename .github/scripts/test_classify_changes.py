"""Regression tests for the CI change classifier."""

import importlib.util
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("classify-changes.py")
SPEC = importlib.util.spec_from_file_location("classify_changes", SCRIPT)
assert SPEC and SPEC.loader
classify_changes = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(classify_changes)


class ClassifyChangesTests(unittest.TestCase):
    def classify(self, paths, event="pull_request"):
        return classify_changes.classify(paths, event)

    def test_web_source_change_builds_web_binaries_and_images(self):
        self.assertEqual(
            self.classify(["apps/web/src/components/TaskListPanel.tsx"]),
            (True, False, True, False, True),
        )

    def test_shared_protocol_fixture_change_runs_rust_and_web_checks(self):
        self.assertEqual(
            self.classify(["apps/web/src/test/fixtures/protocol/task-record.json"]),
            (True, True, True, False, True),
        )

    def test_web_test_change_does_not_require_rust_tests(self):
        self.assertEqual(
            self.classify(["apps/web/src/test/protocolContract.test.ts"]),
            (True, False, True, False, True),
        )

    def test_rust_change_builds_embedded_web_bundle_but_skips_vitest(self):
        self.assertEqual(
            self.classify(["crates/protocol/src/activity.rs"]),
            (False, True, True, False, True),
        )

    def test_cli_reference_change_runs_only_documentation_contract_tests(self):
        self.assertEqual(
            self.classify(["skills/myrlet/references/cli.md"]),
            (False, False, False, True, False),
        )

    def test_storage_limit_change_runs_only_documentation_contract_tests(self):
        self.assertEqual(
            self.classify(["docs/architecture/storage.md"]),
            (False, False, False, True, False),
        )

    def test_other_skill_change_stays_documentation_only(self):
        self.assertEqual(
            self.classify(["skills/myrlet/SKILL.md"]),
            (False, False, False, False, False),
        )

    def test_docs_only_change_skips_builds_on_push_and_pull_request(self):
        paths = ["docs/guides/tasks.md"]
        self.assertEqual(self.classify(paths), (False, False, False, False, False))
        self.assertEqual(
            self.classify(paths, event="push"),
            (False, False, False, False, False),
        )

    def test_dockerfile_change_uses_source_build_without_release_artifacts(self):
        self.assertEqual(
            self.classify(["Dockerfile"]),
            (False, False, True, False, False),
        )

    def test_runtime_entrypoint_change_uses_source_build_without_release_artifacts(self):
        self.assertEqual(
            self.classify(["docker/myrlet-start.sh"]),
            (False, False, True, False, False),
        )

    def test_ci_workflow_change_runs_full_pipeline(self):
        self.assertEqual(
            self.classify([".github/workflows/ci.yml"]),
            (True, True, True, True, True),
        )

    def test_pages_workflow_change_stays_docs_only(self):
        self.assertEqual(
            self.classify([".github/workflows/pages.yml"]),
            (False, False, False, False, False),
        )

    def test_unknown_path_fails_closed(self):
        self.assertEqual(
            self.classify([".github/dependabot.yml"]),
            (True, True, True, True, True),
        )

    def test_tag_builds_images_and_linux_binaries_but_not_edge_release(self):
        self.assertEqual(
            classify_changes.classify_event("push", {}, ref_type="tag"),
            (False, False, True, False, True),
        )

    def test_manual_dispatch_runs_full_pipeline(self):
        self.assertEqual(
            classify_changes.classify_event("workflow_dispatch", {}),
            (True, True, True, True, True),
        )

    def test_empty_diff_fails_closed_to_full_checks(self):
        self.assertEqual(self.classify([]), (True, True, True, True, True))


if __name__ == "__main__":
    unittest.main()
