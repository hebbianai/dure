#!/usr/bin/env python3
"""Claude script hook: what it sends the Hmux broker, and what it keeps.

The broker decides what each Claude hook event reports, with the rules the
desktop applies to local sessions (`dure_provider_hooks::claude`, whose Rust
tests pin them). This hook sends the event as Claude gave it, slims an
oversized one to what those rules read, and keeps the conversation a Claude
process announced until a report naming it reaches the Host.
"""

import contextlib
import importlib.util
import io
import json
from pathlib import Path
import tempfile
import unittest

HOOK = Path(__file__).resolve().parents[2] / "src-tauri/resources/managed-claude-hook.py"

spec = importlib.util.spec_from_file_location("managed_claude_hook", HOOK)
hook = importlib.util.module_from_spec(spec)
spec.loader.exec_module(hook)

FENCE = {
    "workspaceId": "workspace-fixture",
    "sessionId": "session-fixture",
    "runnerPrincipal": "local-user",
    "runnerInstance": "runner-fixture",
    "channelEpoch": "1",
    "hostInstanceId": "host-fixture",
    "terminalEpoch": "terminal-fixture",
}

FAKE_RUNTIME = """#!/usr/bin/env python3
import json, sys
raw = sys.stdin.buffer.read()
with open({log!r}, "a") as log:
    log.write(raw[4:].decode("utf-8") + "\\n")
body = json.dumps({response!r}).encode("utf-8")
sys.stdout.buffer.write(len(body).to_bytes(4, "big") + body)
"""

APPLIED = {"state": "completed", "payload": "applied"}


class BrokerFixture(unittest.TestCase):
    """A stand-in broker that records each request and gives `self.response`."""

    def setUp(self):
        self.root = Path(tempfile.mkdtemp(prefix="claude-hook-broker-"))
        self.state = self.root / "state"
        self.log = self.root / "requests.jsonl"
        self.response = APPLIED

        self.waits = []

    def deliver(self, native, process=41001, state=True):
        """The request the broker received for one hook run by `process`, or
        None when it received none."""
        runtime = self.root / "hmux-runtime"
        runtime.write_text(FAKE_RUNTIME.format(log=str(self.log), response=self.response))
        runtime.chmod(0o700)
        original = (
            hook.HMUX_RUNTIME_EXECUTABLE,
            hook.hook_parent_process,
            hook.wait_for_answers,
        )
        hook.HMUX_RUNTIME_EXECUTABLE = str(runtime)
        hook.hook_parent_process = lambda: process
        # It would replace this process.
        hook.wait_for_answers = self.waits.append
        try:
            hook.report_claude(
                native,
                FENCE,
                hook.time.monotonic() + 5,
                str(self.state) if state else None,
            )
        finally:
            (
                hook.HMUX_RUNTIME_EXECUTABLE,
                hook.hook_parent_process,
                hook.wait_for_answers,
            ) = original
        if not self.log.exists():
            return None
        return json.loads(self.log.read_text().splitlines()[-1])


class ClaudeHookRequestTest(BrokerFixture):
    def test_the_broker_receives_the_event_as_claude_gave_it(self):
        native = {
            "hook_event_name": "PermissionRequest",
            "session_id": "fixture-conversation",
            "tool_name": "Bash",
            "tool_input": {"command": "cargo test", "description": "Run tests"},
            "permission_suggestions": [{"type": "addRules"}],
            "cwd": "/fixture",
        }
        request = self.deliver(native)
        self.assertEqual(
            request,
            {
                "schema": "hmux-managed-agent-state-report-v1",
                "schemaVersion": 4,
                "expectedFence": FENCE,
                "claudeHook": {
                    "event": native,
                    "sourceSequence": str(hook.HOOK_SOURCE_SEQUENCE),
                },
            },
        )

    def test_the_bound_is_measured_as_sent_in_utf8(self):
        # 12k Korean characters are 36 KB of UTF-8, which fits as Claude gave
        # it. Escaped to ASCII they would be 72 KB.
        native = {
            "hook_event_name": "PermissionRequest",
            "session_id": "fixture-conversation",
            "tool_name": "mcp__notion__create_page",
            "tool_input": {"title": "\uac00\ub098", "content": "\uac00" * 12_000},
            "permission_suggestions": [{"type": "addRules"}],
        }
        request = self.deliver(native)
        self.assertEqual(request["claudeHook"]["event"], native)
        raw = self.log.read_bytes().splitlines()[-1]
        self.assertLessEqual(len(raw), hook.MAX_BODY_BYTES)
        self.assertIn("\uac00".encode("utf-8"), raw)

    def test_an_oversized_permission_prompt_keeps_its_whole_input_bounded(self):
        # Any tool's prompt keeps its input, each text cut past the summary,
        # so the broker summarizes it as it would the whole input.
        native = {
            "hook_event_name": "PermissionRequest",
            "session_id": "fixture-conversation",
            "tool_name": "mcp__notion__create_page",
            "tool_input": {
                "title": "\uac00\ub098",
                "content": "\uac00" * 30_000,
                "blocks": [{"text": "\U0001F600" * 9_000}, 7, None],
            },
            "cwd": "/fixture",
        }
        event = self.deliver(native)["claudeHook"]["event"]
        self.assertEqual(
            event["tool_input"],
            {
                "title": "\uac00\ub098",
                "content": "\uac00" * hook.SLIM_TEXT_CHARS,
                "blocks": [{"text": "\U0001F600" * hook.SLIM_TEXT_CHARS}, 7, None],
            },
        )
        self.assertEqual(event["tool_name"], "mcp__notion__create_page")
        self.assertEqual(event["cwd"], "/fixture")
        # A Write keeps its path and the start of its content.
        write = self.deliver({
            "hook_event_name": "PreToolUse",
            "session_id": "fixture-conversation",
            "prompt_id": "fixture-parent-turn",
            "tool_name": "Write",
            "tool_input": {"file_path": "/fixture/notes.md", "content": "x" * 70_000},
        })["claudeHook"]["event"]
        self.assertEqual(
            write["tool_input"],
            {"file_path": "/fixture/notes.md", "content": "x" * hook.SLIM_TEXT_CHARS},
        )
        self.assertEqual(write["prompt_id"], "fixture-parent-turn")

    def test_an_input_too_large_even_bounded_keeps_its_summary_fields(self):
        native = {
            "hook_event_name": "PermissionRequest",
            "session_id": "fixture-conversation",
            "tool_name": "MultiEdit",
            "tool_input": {
                "file_path": "/fixture/notes.md",
                "edits": [{"old_string": "\uac00" * 5_000, "new_string": "x"}] * 20,
            },
        }
        event = self.deliver(native)["claudeHook"]["event"]
        self.assertEqual(event["tool_input"], {"file_path": "/fixture/notes.md"})

    def test_an_event_that_fits_in_no_form_is_said_not_reported(self):
        stderr = io.StringIO()
        with contextlib.redirect_stderr(stderr):
            request = self.deliver({
                "hook_event_name": "Stop",
                "session_id": "x" * (hook.MAX_BODY_BYTES + 1),
            })
        self.assertIsNone(request)
        self.assertIn("was not reported", stderr.getvalue())


class ClaudeHookSlimmingTest(unittest.TestCase):
    def setUp(self):
        self.transcript = Path(tempfile.mkdtemp(prefix="claude-hook-slim-")) / "t.jsonl"

    def test_slimmed_permission_prompt_keeps_what_it_asks(self):
        native = {
            "hook_event_name": "PermissionRequest",
            "session_id": "fixture-conversation",
            "tool_name": "Write",
            "tool_input": {"file_path": "/fixture/notes.md", "content": "x" * 70000},
            "cwd": "/fixture",
        }
        bounded, summarized = (json.loads(hook.fitting((form,))) for form in hook.slimmed_events(native))
        self.assertEqual(
            bounded["tool_input"],
            {"file_path": "/fixture/notes.md", "content": "x" * hook.SLIM_TEXT_CHARS},
        )
        self.assertEqual(summarized["tool_input"], {"file_path": "/fixture/notes.md"})
        for slim in (bounded, summarized):
            # The path alone does not show that the content was dropped.
            self.assertIs(slim["tool_input_slimmed"], True)
            self.assertEqual(slim["cwd"], "/fixture")

    def test_slimmed_permission_prompt_keeps_whose_it_is_and_the_sandbox(self):
        native = {
            "hook_event_name": "PermissionRequest",
            "session_id": "fixture-conversation",
            "agent_id": "agent-1",
            "agent_type": "Explore",
            "tool_name": "Bash",
            "tool_input": {
                "command": "ls",
                "description": "x" * 70000,
                "dangerouslyDisableSandbox": True,
            },
        }
        for form in hook.slimmed_events(native):
            slim = json.loads(hook.fitting((form,)))
            self.assertEqual(slim["agent_type"], "Explore")
            self.assertIs(slim["tool_input"]["dangerouslyDisableSandbox"], True)
            self.assertEqual(slim["tool_input"]["command"], "ls")

    def test_slimmed_body_keeps_the_transcript_path(self):
        native = {
            "hook_event_name": "PreToolUse",
            "session_id": "fixture-conversation",
            "tool_name": "Write",
            "transcript_path": str(self.transcript),
            "tool_input": {"content": "x" * 70_000},
        }
        for slimmed in hook.slimmed_events(native):
            self.assertEqual(slimmed["transcript_path"], str(self.transcript))

    def test_slimming_keeps_what_a_turn_end_says(self):
        for native in (
            {
                "hook_event_name": "StopFailure",
                "session_id": "fixture-conversation",
                "prompt_id": "fixture-parent-turn",
                "agent_id": "fixture-subagent",
                "error": "authentication_failed",
                "last_assistant_message": "Not logged in · Please run /login",
            },
            {
                "hook_event_name": "Notification",
                "session_id": "fixture-conversation",
                "notification_type": "auth_success",
                "message": "Claude Code login successful",
            },
        ):
            slim = hook.slim_event(native, None)
            self.assertEqual(
                slim,
                {
                    key: value
                    for key, value in native.items()
                    if key not in ("last_assistant_message", "message")
                },
            )

    def test_slimming_never_invents_an_empty_registry(self):
        cases = json.loads(
            (Path(__file__).parent / "fixtures/claude-background-work.json").read_text()
        )
        for case in cases:
            with self.subTest(case=case["name"]):
                native = {"session_id": "fixture-conversation", **case["input"]}
                slim = hook.slim_event(native, None)
                for field in ("background_tasks", "session_crons"):
                    if native.get(field) == []:
                        self.assertEqual(slim[field], [])
                    else:
                        self.assertNotIn(field, slim)


class ClaudeConversationAnnouncementTest(BrokerFixture):
    """Claude moves its own process to another conversation for /clear,
    /resume and /branch (SessionStart `clear`, `resume`, `fork`). A
    background session copied with /fork is another Claude process with the
    pane's fence, and reports SessionStart `fork` too. The broker sends an
    announcement on only with a report that names its conversation, and says
    so by naming that conversation."""

    PANE = 41001
    BACKGROUND = 41002

    def session_start(self, source, conversation_id, **extra):
        native = {
            "hook_event_name": "SessionStart",
            "source": source,
            "session_id": conversation_id,
        }
        native.update(extra)
        return native

    def prompt(self, conversation_id):
        return {
            "hook_event_name": "UserPromptSubmit",
            "session_id": conversation_id,
            "prompt_id": "fixture-prompt-{}".format(conversation_id),
        }

    def named(self, conversation_id):
        return dict(APPLIED, reportedConversationId=conversation_id)

    def test_clear_announces_its_conversation_until_a_report_names_it(self):
        # `/clear` writes the new transcript once a prompt lands, so the
        # reports before then name no conversation.
        cleared = self.deliver(self.session_start("clear", "conversation-cleared"), self.PANE)
        self.assertEqual(cleared["announcedByProcess"], self.PANE)
        self.response = self.named("conversation-cleared")
        first = self.deliver(self.prompt("conversation-cleared"), self.PANE)
        self.assertEqual(first["announcedByProcess"], self.PANE)
        # Delivered with a report naming it, the announcement is spent.
        later = self.deliver(self.prompt("conversation-cleared"), self.PANE)
        self.assertNotIn("announcedByProcess", later)

    def test_resume_and_branch_announce_with_their_session_start(self):
        for source, conversation_id in (("resume", "conversation-resumed"), ("fork", "conversation-branch")):
            with self.subTest(source=source):
                self.response = self.named(conversation_id)
                started = self.deliver(self.session_start(source, conversation_id), self.PANE)
                self.assertEqual(started["announcedByProcess"], self.PANE)
                self.assertNotIn(
                    "announcedByProcess",
                    self.deliver(self.prompt(conversation_id), self.PANE),
                )

    def test_each_process_announces_only_its_own_conversation(self):
        self.deliver(self.session_start("clear", "conversation-cleared"), self.PANE)
        copied = self.deliver(self.session_start("fork", "conversation-copy"), self.BACKGROUND)
        # The broker sees which process announced it, and that process is
        # not the Host's provider.
        self.assertEqual(copied["announcedByProcess"], self.BACKGROUND)
        self.assertEqual(
            self.deliver(self.prompt("conversation-cleared"), self.PANE)["announcedByProcess"],
            self.PANE,
        )
        self.assertNotIn(
            "announcedByProcess",
            self.deliver(self.prompt("conversation-copy"), self.PANE),
        )

    def test_an_announcement_is_kept_until_a_report_naming_it_is_delivered(self):
        self.deliver(self.session_start("clear", "conversation-cleared"), self.PANE)
        for response in (
            {
                "state": "refused",
                "payload": {"code": "hmux_agent_state_report_receipt_timeout", "message": "fixture"},
            },
            APPLIED,
            self.named("conversation-other"),
        ):
            self.response = response
            delivered = self.deliver(self.prompt("conversation-cleared"), self.PANE)
            self.assertEqual(delivered["announcedByProcess"], self.PANE, response)

    def test_nothing_is_announced_without_hook_state_a_process_or_the_main_agent(self):
        self.deliver(self.session_start("clear", "conversation-stateless"), self.PANE, state=False)
        self.assertNotIn(
            "announcedByProcess",
            self.deliver(self.prompt("conversation-stateless"), self.PANE, state=False),
        )
        self.deliver(self.session_start("clear", "conversation-unnamed"), None)
        self.assertNotIn(
            "announcedByProcess",
            self.deliver(self.prompt("conversation-unnamed"), None),
        )
        self.deliver(
            self.session_start("startup", "conversation-subagent", agent_id="fixture-subagent"),
            self.PANE,
        )
        self.assertNotIn(
            "announcedByProcess",
            self.deliver(self.prompt("conversation-subagent"), self.PANE),
        )
        self.assertNotIn(
            "announcedByProcess",
            self.deliver({"hook_event_name": "Stop"}, self.PANE),
        )

    def test_an_announcement_at_the_bound_still_reaches_the_broker(self):
        """A Stop that just fits without the announcement must not be lost
        once the announcement joins it."""
        self.deliver(self.session_start("clear", "conversation-cleared"), self.PANE)
        stop = {
            "hook_event_name": "Stop",
            "session_id": "conversation-cleared",
            "prompt_id": "fixture-prompt-conversation-cleared",
            "background_tasks": [],
            "session_crons": [],
            "last_assistant_message": "",
        }
        plain = next(hook.claude_hook_requests(stop, FENCE, None))
        stop["last_assistant_message"] = "x" * (hook.MAX_BODY_BYTES - len(hook.encoded(plain)))
        plain = next(hook.claude_hook_requests(stop, FENCE, None))
        self.assertEqual(len(hook.encoded(plain)), hook.MAX_BODY_BYTES)
        delivered = self.deliver(stop, self.PANE)
        self.assertEqual(delivered["announcedByProcess"], self.PANE)
        self.assertEqual(delivered["claudeHook"]["event"], hook.slim_event(stop, None))
        self.assertLessEqual(
            len(self.log.read_bytes().splitlines()[-1]), hook.MAX_BODY_BYTES
        )

    def test_the_hook_names_its_parent_as_the_claude_process(self):
        self.assertEqual(hook.hook_parent_process(), hook.os.getppid())


if __name__ == "__main__":
    unittest.main()
