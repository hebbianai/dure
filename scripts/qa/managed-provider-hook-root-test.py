"""Exercise hook root selection with a disposable home and a fixture broker.

Run with: python3 scripts/qa/managed-provider-hook-root-test.py
No provider, native runtime, or live credentials are used.
"""

import json
import os
from pathlib import Path
import selectors
import subprocess
import sys
import tempfile
import time
import unittest


HOOK = Path(__file__).resolve().parents[2] / "src-tauri/resources/managed-claude-hook.py"

# A state-report broker that records each request it is handed.
FAKE_RUNTIME = """#!{python}
import sys
frame = sys.stdin.buffer.read()
with open({log!r}, "ab") as log:
    log.write(frame[4:] + b"\\n")
body = b'{{"state":"completed","payload":"applied"}}'
sys.stdout.buffer.write(len(body).to_bytes(4, "big") + body)
"""


class HookRootTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="dure-hook-root-")
        self.addCleanup(temporary.cleanup)
        scratch = Path(temporary.name)
        self.home = scratch / "home"
        self.home.mkdir(mode=0o700)
        self.legacy = self.home / ".hebbian"
        self.canonical = self.home / ".dure"
        self.log = scratch / "requests.jsonl"
        runtime = scratch / "hmux-runtime"
        runtime.write_text(FAKE_RUNTIME.format(python=sys.executable, log=str(self.log)))
        runtime.chmod(0o700)
        self.hook = scratch / "managed-claude-hook.py"
        self.hook.write_text(HOOK.read_text().replace(
            '"__DURE_HMUX_RUNTIME_EXECUTABLE__"', json.dumps(str(runtime)),
        ))
        self.environment = {
            "PATH": os.defpath,
            "HOME": str(self.home),
            "HMUX_DISCOVERY_ROOT": str(scratch / "discovery"),
            "HMUX_SESSION_ID": "fixture-session",
            "HMUX_WORKSPACE_ID": "fixture-workspace",
            "HMUX_RUNNER_PRINCIPAL": "fixture-user",
            "HMUX_RUNNER_INSTANCE": "fixture-runner",
            "HMUX_CHANNEL_EPOCH": "7",
            "HMUX_HOST_INSTANCE_ID": "fixture-host",
            "HMUX_TERMINAL_EPOCH": "fixture-terminal",
        }

    def requests(self):
        if not self.log.exists():
            return []
        return [json.loads(line) for line in self.log.read_text().splitlines()]

    def invoke(self, event="PreToolUse", **fields):
        payload = {"hook_event_name": event, "session_id": "fixture-conversation", **fields}
        result = subprocess.run(
            [sys.executable, str(self.hook), "claude", "--managed-direct"],
            cwd=self.home, env=self.environment, input=json.dumps(payload),
            text=True, capture_output=True, timeout=5,
        )
        self.assertEqual((result.returncode, result.stdout, result.stderr), (0, "", ""))

    def assert_reports(self, events):
        self.assertEqual([request["claudeHook"]["event"] for request in self.requests()], [
            {"hook_event_name": event, "session_id": "fixture-conversation"}
            for event in events
        ])
        for request in self.requests():
            self.assertEqual(request["expectedFence"]["session_id"], "fixture-session")

    def test_legacy_root_reports_repeatedly_without_mutating_legacy(self):
        self.legacy.mkdir(mode=0o700)
        (self.legacy / "marker").write_text("legacy")
        self.invoke()
        self.invoke()
        self.assertEqual(sorted(p.name for p in self.legacy.iterdir()), ["marker"])
        self.assertFalse(self.canonical.exists())
        self.assert_reports(["PreToolUse", "PreToolUse"])

    def test_unsafe_canonical_entry_does_not_redirect_writes_into_legacy(self):
        self.canonical.write_text("unsafe canonical entry")
        self.legacy.mkdir(mode=0o700)
        self.invoke()
        self.assertFalse((self.legacy / "hook-throttle").exists())
        self.assertEqual(self.canonical.read_text(), "unsafe canonical entry")
        self.assert_reports(["PreToolUse"])

    def test_canonical_root_wins_and_coalesces_only_pre_tool_use(self):
        self.legacy.mkdir(mode=0o700)
        self.canonical.mkdir(mode=0o700)
        self.invoke()
        self.invoke()
        self.assertTrue((self.canonical / "hook-throttle/pretooluse-fixture-session.stamp").is_file())
        self.assertFalse((self.legacy / "hook-throttle").exists())
        self.assert_reports(["PreToolUse"])

    def test_anything_else_the_main_thread_reports_ends_the_coalescing(self):
        # A turn its Stop hook keeps going: its next tool call reports, as a
        # subagent's own events never end the parent's coalescing.
        self.canonical.mkdir(mode=0o700)
        self.invoke()
        self.invoke()
        self.invoke("PermissionRequest", agent_id="agent-1")
        self.invoke()
        self.invoke("Stop")
        self.assertFalse((self.canonical / "hook-throttle/pretooluse-fixture-session.stamp").exists())
        self.invoke()
        self.invoke()
        self.assertEqual([request["claudeHook"]["event"] for request in self.requests()], [
            {"hook_event_name": event, "session_id": "fixture-conversation", **fields}
            for event, fields in [
                ("PreToolUse", {}), ("PermissionRequest", {"agent_id": "agent-1"}),
                ("Stop", {}), ("PreToolUse", {}),
            ]
        ])

    def test_explicit_root_retains_coalescing(self):
        explicit = self.home / "explicit"
        explicit.mkdir(mode=0o700)
        self.environment["DURE_HOME"] = str(explicit)
        self.invoke()
        self.invoke()
        self.assertTrue((explicit / "hook-throttle/pretooluse-fixture-session.stamp").is_file())
        self.assertFalse(self.canonical.exists())
        self.assert_reports(["PreToolUse"])

    def test_fresh_home_writes_only_canonical_state(self):
        self.invoke()
        self.assertTrue((self.canonical / "hook-throttle/pretooluse-fixture-session.stamp").is_file())
        self.assertFalse(self.legacy.exists())

    def test_source_sequence_is_captured_before_stdin_and_preserved_in_transport(self):
        before = time.clock_gettime_ns(time.CLOCK_MONOTONIC)
        process = subprocess.Popen(
            [sys.executable, "-c", (
                "import runpy,sys; sys.argv=sys.argv[1:]; "
                "hook=runpy.run_path(sys.argv[0]); "
                "print('ready',flush=True); hook['main']()"
            ), str(self.hook), "claude", "--managed-direct"],
            cwd=self.home, env=self.environment, stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
        )
        # The harness acknowledges source capture before supplying stdin. No
        # scheduler-speed assumption or production delay is needed.
        try:
            with selectors.DefaultSelector() as ready:
                ready.register(process.stdout, selectors.EVENT_READ)
                self.assertTrue(ready.select(timeout=5), "Hook import did not finish")
                self.assertEqual(process.stdout.readline(), "ready\n")
            supplied = time.clock_gettime_ns(time.CLOCK_MONOTONIC)
            output = process.communicate(json.dumps({
                "hook_event_name": "UserPromptSubmit", "session_id": "fixture-conversation",
            }), timeout=5)
        finally:
            if process.poll() is None:
                process.terminate()
                process.communicate(timeout=5)
        self.assertEqual((process.returncode, *output), (0, "", ""))
        sequences = [int(request["claudeHook"]["sourceSequence"]) for request in self.requests()]
        self.assertEqual(len(sequences), 1)
        self.assertLessEqual(before, sequences[0])
        self.assertLess(sequences[0], supplied)


if __name__ == "__main__":
    unittest.main()
