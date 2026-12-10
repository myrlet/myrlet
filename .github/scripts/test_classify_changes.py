"""Regression tests for the CI change classifier.

The shared Web protocol fixtures are asserted by the Rust
`crates/protocol/tests/web_contract.rs`, so a Web-only PR that edits a fixture
must still request the Rust checks. Ordinary frontend changes stay Web-only.
"""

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

    def test_web_only_source_change_stays_web_only(self):
        self.assertEqual(
            self.classify(["apps/web/src/components/TaskListPanel.tsx"]),
            (True, False, True, False),
        )

    def test_shared_protocol_fixture_change_runs_rust(self):
        self.assertEqual(
            self.classify(["apps/web/src/test/fixtures/protocol/task-record.json"]),
            (True, True, True, False),
        )

    def test_cli_reference_change_runs_documentation_contract_tests(self):
        self.assertEqual(
            self.classify(["skills/myrlet/references/cli.md"]),
            (False, False, False, True),
        )

    def test_storage_limit_change_runs_documentation_contract_tests(self):
        self.assertEqual(
            self.classify(["docs/architecture/storage.md"]),
            (False, False, False, True),
        )

    def test_other_skill_change_stays_documentation_only(self):
        self.assertEqual(
            self.classify(["skills/myrlet/SKILL.md"]),
            (False, False, False, False),
        )

    def test_web_protocol_contract_test_change_stays_web_only(self):
        self.assertEqual(
            self.classify(["apps/web/src/test/protocolContract.test.ts"]),
            (True, False, True, False),
        )

    def test_rust_change_runs_web_and_rust(self):
        self.assertEqual(
            self.classify(["crates/protocol/src/activity.rs"]),
            (True, True, True, False),
        )

    def test_docs_only_change_runs_nothing_on_pull_request(self):
        self.assertEqual(
            self.classify(["docs/guides/tasks.md"]),
            (False, False, False, False),
        )

    def test_push_event_always_runs_docker(self):
        self.assertEqual(
            self.classify(["docs/guides/tasks.md"], event="push"),
            (False, False, True, False),
        )

    def test_ci_workflow_change_skips_docker_build(self):
        self.assertEqual(
            self.classify([".github/workflows/ci.yml"]),
            (True, True, False, False),
        )

    def test_empty_diff_fails_closed_to_full_checks(self):
        self.assertEqual(self.classify([]), (True, True, True, True))


if __name__ == "__main__":
    unittest.main()
