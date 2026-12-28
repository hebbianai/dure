"""Process-level regression for the managed hook's three-second caller budget.

Uses disposable provider/runtime executables, no live session or credentials.
Run with: python3 scripts/qa/managed-provider-hook-budget-test.py
"""

import io
import json
import os
import runpy
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
import unittest


HOOK = Path(__file__).resolve().parents[2] / "src-tauri/resources/managed-claude-hook.py"


class Record(io.BytesIO):
    def __init__(self, data):
        super().__init__(data)
        self.reads = []

    def read(self, size=-1):
        self.reads.append(size)
        return super().read(size)

    def readinto(self, part):
        self.reads.append(len(part))
        return super().readinto(part)

    def readline(self, size=-1):
        self.reads.append(size)
        return super().readline(size)


class ManagedHookBudgetTest(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="dure-hook-budget-")
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        self.environment = {
            "PATH": str(self.root) + os.pathsep + os.defpath,
            "HOME": str(self.root),
            "DURE_HOME": str(self.root),
            "HMUX_DISCOVERY_ROOT": str(self.root / "discovery"),
            "HMUX_SESSION_ID": "hook-budget-session",
            "HMUX_WORKSPACE_ID": "hook-budget-workspace",
            "HMUX_RUNNER_PRINCIPAL": "fixture-user",
            "HMUX_RUNNER_INSTANCE": "fixture-runner",
            "HMUX_CHANNEL_EPOCH": "1",
            "HMUX_HOST_INSTANCE_ID": "fixture-host",
            "HMUX_TERMINAL_EPOCH": "fixture-terminal",
        }
        self.executable("codex", """
import time
Path('provider-started').touch()
time.sleep(30)
""")
        runtime = self.executable("runtime", """
import json, os, time
body = sys.stdin.buffer.read()
request = json.loads(body[4:])
Path('report.json').write_text(json.dumps(request))
with Path('reports.jsonl').open('a') as reports:
    reports.write(json.dumps(request) + '\\n')
time.sleep(float(os.environ.get('REPORT_DELAY', '0')))
Path('acknowledged').touch()
reply = json.dumps({'state': 'completed'}).encode()
sys.stdout.buffer.write(len(reply).to_bytes(4, 'big') + reply)
""")
        self.hook = self.root / "managed-codex-notify.sh"
        self.hook.write_text(HOOK.read_text().replace(
            '"__DURE_HMUX_RUNTIME_EXECUTABLE__"', json.dumps(str(runtime)),
        ))

    def test_pre_compact_stops_between_parts_when_the_clock_expires(self):
        search = runpy.run_path(str(self.hook))["last_summary_is_long"]

        record = Record(b"x" * (3 * 1024 * 1024))
        self.assertFalse(search(record, "current", lambda: bool(record.reads)))
        self.assertEqual(record.reads, [1024 * 1024])

    def test_pre_compact_large_records_are_read_in_parts(self):
        search = runpy.run_path(str(self.hook))["last_summary_is_long"]
        part = 1024 * 1024
        prefix = b'{"type":"user","isCompactSummary":true,"message":{"content":"'
        suffix = b'"}}'

        def summary(size):
            return prefix + b"x" * (size - len(prefix) - len(suffix)) + suffix

        def check(data, expected):
            record = Record(data)
            self.assertEqual(search(record, "current", lambda: False), expected)
            self.assertTrue(all(0 < n <= part for n in record.reads), record.reads)

        long = summary(110_000) + b"\n"
        row = b'{"type":"assistant","message":{"content":"no summary here"}}\n'
        check(long + row * (30 * part // len(row) + 1), True)
        check(long + b"y" * (32 * part), True)
        check(summary(8 * part) + b"\n", True)
        check(summary(8 * part + 1), False)

    def executable(self, name, body):
        target = self.root / name
        target.write_text(f"#!{sys.executable}\nimport sys\nfrom pathlib import Path\n" + body)
        target.chmod(0o700)
        return target

    def invoke(self, payload, *, args=(), input_delay=0, report_delay=0, caller_timeout=3):
        # The isolated process group belongs only to this fixture invocation.
        # Kill/reap it even when the caller's deadline interrupts the old hook.
        with subprocess.Popen(
            [sys.executable, str(self.hook), *args],
            cwd=self.root,
            env={**self.environment, "REPORT_DELAY": str(report_delay)},
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            start_new_session=True,
        ) as child:
            started = time.monotonic()
            try:
                time.sleep(input_delay)
                stdout, stderr = child.communicate(
                    json.dumps(payload).encode() if payload is not None else b"",
                    timeout=max(0.01, caller_timeout - (time.monotonic() - started)),
                )
                self.assertEqual(child.returncode, 0, stderr.decode())
                self.assertEqual(stdout, b"")
                return time.monotonic() - started
            except subprocess.TimeoutExpired:
                self.fail(f"managed hook exceeded its caller's {caller_timeout}-second budget")
            finally:
                try:
                    os.killpg(child.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                child.communicate()

    QUESTION = {
        "hook_event_name": "PermissionRequest", "session_id": "conversation-question",
        "tool_name": "AskUserQuestion", "tool_input": {"questions": [{
            "question": "Où déployer ?", "options": [{"label": "Zürich"}, {"label": "東京"}],
        }]},
    }

    def ask(self, payload, reply):
        """Run the Claude hook once with a runtime that answers its report with
        `reply` and prints `ANSWERS` as the wait. Returns the hook's process,
        what it printed and every run of the runtime."""
        runs = self.root / "runs.jsonl"
        runs.unlink(missing_ok=True)
        runtime = self.executable("asking-runtime", f"""
import json, os
size = int.from_bytes(sys.stdin.buffer.read(4), 'big')
run = dict(arguments=sys.argv[1:], process=os.getpid(), parent=os.getppid(),
           request=json.loads(sys.stdin.buffer.read(size)),
           input_ends=sys.stdin.buffer.read() == b'')
with Path('runs.jsonl').open('a') as record:
    record.write(json.dumps(run) + '\\n')
if sys.argv[2] == 'internal-hmux-managed-question-wait':
    print('ANSWERS')
else:
    reply = {json.dumps(reply)!r}.encode()
    sys.stdout.buffer.write(len(reply).to_bytes(4, 'big') + reply)
""")
        script = self.root / "managed-claude-hook.py"
        script.write_text(HOOK.read_text().replace(
            '"__DURE_HMUX_RUNTIME_EXECUTABLE__"', json.dumps(str(runtime)),
        ))
        with subprocess.Popen(
            [sys.executable, str(script), "claude", "--managed-direct", "--terminal-events"],
            cwd=self.root, env=self.environment,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        ) as child:
            stdout, stderr = child.communicate(json.dumps(payload).encode(), timeout=30)
            self.assertEqual((child.returncode, stderr), (0, b""))
        return child.pid, stdout, [json.loads(run) for run in runs.read_text().splitlines()]

    def test_the_hook_of_a_question_goes_on_as_the_wait_for_exactly_its_report(self):
        for outcome in ("applied", "no_op"):
            process, printed, runs = self.ask(
                self.QUESTION, {"state": "completed", "payload": outcome})
            self.assertEqual(printed, b"ANSWERS\n")
            report, wait = runs
            # The process Claude started waits itself, and no other beside it.
            self.assertEqual((wait["process"], wait["parent"]), (process, os.getpid()))
            self.assertEqual(
                wait["arguments"], ["--no-autostart", "internal-hmux-managed-question-wait"])
            self.assertTrue(wait["input_ends"])
            reported = report["request"]
            self.assertEqual(reported["claudeHook"]["event"], self.QUESTION)
            self.assertEqual(wait["request"], {
                "schema": "hmux-managed-question-wait-v1",
                "expectedFence": reported["expectedFence"],
                "sourceSequence": reported["claudeHook"]["sourceSequence"],
                "event": self.QUESTION,
            })

    def test_a_hook_with_nothing_to_wait_for_ends_with_its_report(self):
        applied = {"state": "completed", "payload": "applied"}
        refused = {"state": "refused", "payload": {"code": "hmux_agent_state_report_refused"}}
        for payload, reply in (
            ({**self.QUESTION, "tool_name": "Bash"}, applied),
            ({**self.QUESTION, "hook_event_name": "PreToolUse"}, applied),
            (self.QUESTION, refused),
            (self.QUESTION, {"state": "completed", "payload": "dropped_exited"}),
            (self.QUESTION, {}),
            (self.QUESTION, "no object"),
        ):
            with self.subTest(payload=payload, reply=reply):
                _, printed, runs = self.ask(payload, reply)
                self.assertEqual((printed, len(runs)), (b"", 1))

    def test_notify_and_goal_lookup_share_the_callers_deadline(self):
        self.invoke(None, args=[json.dumps({
            "type": "agent-turn-complete", "thread-id": "conversation-stop",
            "turn-id": "turn-stop-1", "last-assistant-message": "done",
        })], report_delay=1.2)
        self.assertTrue((self.root / "provider-started").exists())
        self.assertFalse((self.root / "acknowledged").exists())
        request = json.loads((self.root / "report.json").read_text())
        self.assertEqual(len((self.root / "reports.jsonl").read_text().splitlines()), 1)
        self.assertEqual(request["expectedFence"]["terminal_epoch"], "fixture-terminal")
        self.assertEqual(request["report"]["request_id"], "turn-stop-1")
        self.assertEqual(request["report"]["activity"], "waiting")
        self.assertFalse(request["report"]["turn_completed"])
        self.assertNotIn("turn_completion_id", request["report"])

    def test_input_and_reporting_share_one_deadline(self):
        self.invoke({
            "hook_event_name": "UserPromptSubmit", "session_id": "conversation-start",
            "turn_id": "turn-start-1",
        }, input_delay=1.4, report_delay=2)
        self.assertTrue((self.root / "report.json").exists())
        self.assertFalse((self.root / "acknowledged").exists())

    def test_only_claudes_session_start_outwaits_a_slow_host(self):
        # Claude reports its start once; nothing repeats it (#3458).
        script = self.hook.read_text()
        self.hook = self.root / "managed-claude-hook.py"
        self.hook.write_text(script)
        claude = ["claude", "--managed-direct", "--terminal-events"]
        event = {"session_id": "conversation-start", "cwd": str(self.root)}
        # A compaction reports a start too, but can come inside a turn.
        for short in ({"hook_event_name": "Stop"},
                      {"hook_event_name": "SessionStart", "source": "compact"}):
            self.invoke({**short, **event}, args=claude, report_delay=4)
            self.assertFalse((self.root / "acknowledged").exists(), short)
        self.invoke({"hook_event_name": "SessionStart", "source": "resume", **event}, args=claude,
                    report_delay=4, caller_timeout=30)
        self.assertTrue((self.root / "acknowledged").exists())

    def test_interrupt_settles_the_same_turn_without_goal_lookup_or_completion(self):
        identity = {"session_id": "conversation-interrupt", "turn_id": "turn-interrupt-1"}
        self.invoke({"hook_event_name": "UserPromptSubmit", **identity})
        self.invoke({"hook_event_name": "Interrupt", **identity})
        reports = [json.loads(line) for line in (self.root / "reports.jsonl").read_text().splitlines()]
        self.assertEqual(len(reports), 2)
        self.assertEqual(reports[0]["report"]["activity"], "working")
        self.assertEqual(reports[1]["expectedFence"], reports[0]["expectedFence"])
        self.assertEqual(reports[1]["report"], {
            "request_id": identity["turn_id"], "identity_only": False,
            "activity": "waiting", "attention": "none", "turn_completed": False,
            "conversation_identity": {
                "provider_id": "codex", "conversation_id": identity["session_id"],
            },
        })
        self.assertFalse((self.root / "provider-started").exists())

    def test_interrupt_rejects_missing_or_invalid_identity(self):
        for identity in (
            {"session_id": "conversation-interrupt"},
            {"session_id": "conversation-interrupt", "turn_id": "invalid/turn"},
            {"session_id": "invalid/conversation", "turn_id": "turn-interrupt-1"},
        ):
            with self.subTest(identity=identity):
                self.invoke({"hook_event_name": "Interrupt", **identity})
                self.assertFalse((self.root / "report.json").exists())
                self.assertFalse((self.root / "provider-started").exists())

    def test_legacy_user_notify_is_preserved_after_goal_lookup_timeout(self):
        notify = self.executable("notify", "Path('user-notify').write_text(sys.argv[1])\n")
        payload = json.dumps({
            "type": "agent-turn-complete", "thread-id": "conversation-notify",
            "turn-id": "turn-notify-1", "last-assistant-message": "continuing",
        })
        self.invoke(None, args=[str(notify), payload])
        self.assertEqual((self.root / "user-notify").read_text(), payload)
        self.assertTrue((self.root / "provider-started").exists())

    def test_invalid_identity_does_not_launch_runtime(self):
        self.invoke(None, args=[json.dumps({
            "type": "agent-turn-complete", "thread-id": "conversation-stop",
            "turn-id": "invalid/turn",
        })])
        self.assertFalse((self.root / "report.json").exists())
        self.assertFalse((self.root / "provider-started").exists())

    def test_stop_and_notify_have_only_one_completion_writer(self):
        self.executable("codex", """
import json
with Path('provider-starts').open('a') as starts:
    starts.write('start\\n')
for line in sys.stdin:
    request = json.loads(line)
    if request.get('method') == 'thread/goal/get':
        print(json.dumps({'id': request['id'], 'result': {'goal': None}}), flush=True)
""")
        # Already-running providers can retain the formerly installed Stop
        # hook. Refreshing its script must not create a second completion path.
        self.invoke({
            "hook_event_name": "Stop", "session_id": "conversation-complete",
            "turn_id": "turn-complete-1",
        })
        self.assertFalse((self.root / "provider-starts").exists())
        self.assertFalse((self.root / "report.json").exists())
        self.invoke(None, args=[json.dumps({
            "type": "agent-turn-complete", "thread-id": "conversation-complete",
            "turn-id": "turn-complete-1",
        })])
        self.assertEqual((self.root / "provider-starts").read_text().splitlines(), ['start'])
        reports = (self.root / "reports.jsonl").read_text().splitlines()
        self.assertEqual(len(reports), 1)
        report = json.loads(reports[0])["report"]
        self.assertTrue(report["turn_completed"])
        self.assertEqual(report["turn_completion_id"], "turn-complete-1")


if __name__ == "__main__":
    unittest.main(verbosity=2)
