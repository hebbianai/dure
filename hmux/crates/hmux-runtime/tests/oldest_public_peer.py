"""Use the tagged hook's own requests, its sibling broker and its CLI."""

import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import time

version, cli, *hooks = sys.argv[1:]
runtime = Path(cli).with_name("hmux-runtime")


def run(*args):
    return subprocess.check_output([cli, *args], text=True, timeout=15)


def check_terminal(session, target=(), guard=()):
    assert session in run("--json", "ls")
    # send-keys attaches as controller. Read the shell result as an observer.
    run("send-keys", "-t", session, *target, *guard, "echo peer-$((6*7))", "Enter")
    deadline = time.monotonic() + 15
    while "peer-42" not in run("read" if target else "screen", session, *target):
        assert time.monotonic() < deadline, session
        time.sleep(0.05)


assert run("--version").strip() == f"hmux {version}"
info = subprocess.check_output(
    [runtime, "--no-autostart", "hmux-build-info"], timeout=15
)
assert json.loads(info)["buildId"].startswith(version + "+"), info

if "PEER_FENCE" not in os.environ:
    check_terminal("oldest-peer")
    if not hooks:
        # Repeat the same recipe so only the active name can refuse it.
        result = subprocess.run(
            [cli, "new", "--name", "oldest-peer", "--runtime", runtime, "/bin/sh"],
            capture_output=True, text=True, timeout=15,
        )
        assert result.returncode and "active Hmux session" in result.stderr, result
        assert len(json.loads(run("--json", "ls"))) == 1
    run("kill", "oldest-peer")
    sys.exit(0)

provider = os.environ["PEER_PROVIDER"]
expected = os.environ["PEER_FENCE"]
fence = json.loads(expected)
target = ["--workspace", fence["workspace_id"]]
guard = ["--expected-fence-json", expected]
check_terminal(fence["session_id"], target, guard)

if not hooks:
    import fcntl

    listing = run("--json", "ls")
    Path("listing.json").write_text(listing)
    root = Path(os.environ["HMUX_DISCOVERY_ROOT"])
    path = next(p for p in root.rglob("manifest.json") if fence["session_id"] in p.read_text())
    common = json.loads(path.read_text())["manifest"]["common"]
    assert len(common["capabilities"]) == 64
    assert len(common["additional_capabilities"]) == 2
    assert "additional_capabilities" not in listing

    run("kill", fence["session_id"], *target, *guard, "--runtime", runtime)
    # Wait until the Host no longer protects the directory with its lock.
    deadline = time.monotonic() + 15
    with path.with_name("lifetime.lock").open("r+b") as lock:
        while True:
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                break
            except BlockingIOError:
                assert time.monotonic() < deadline
                time.sleep(0.05)
    assert json.loads(path.read_text())["lifecycle"] == "exited"
    checkpoint = path.with_name("presentation.json")
    saved = checkpoint.read_bytes()
    assert saved
    aged = time.time() - 45 * 86400
    for entry in [*path.parent.rglob("*"), path.parent]:
        if not entry.is_symlink():
            os.utime(entry, (aged, aged))
    run("--json", "gc", "--apply", "--all-eligible")
    assert path.exists() and checkpoint.read_bytes() == saved
    sys.exit(0)

spec = importlib.util.spec_from_file_location("hook", hooks[0])
hook = importlib.util.module_from_spec(spec)
spec.loader.exec_module(hook)
# No external provider or goal server. A finished turn has no successor.
hook.codex_goal_lifecycle = lambda thread, deadline: "none"
transcript = Path("conversation.jsonl").resolve()
transcript.touch()


def event(turn, end=False):
    hook.HOOK_SOURCE_SEQUENCE = time.monotonic_ns()
    native = {
        "hook_event_name": "Stop" if end else "UserPromptSubmit",
        "session_id": "peer-conversation",
    }
    if provider == "codex":
        native["turn_id"] = turn
        if end:
            native = {
                "type": "agent-turn-complete",
                "thread-id": native["session_id"],
                "turn-id": turn,
            }
        return hook.codex_report(native, fence, time.monotonic() + 10)
    native.update(
        prompt_id=turn,
        background_tasks=[],
        session_crons=[],
        transcript_path=str(transcript),
    )
    if hasattr(hook, "claude_report"):
        return hook.claude_report(native, fence)
    return next(hook.claude_hook_requests(native, fence, None))


def send(request):
    data = json.dumps(request).encode()
    frame = subprocess.check_output(
        [runtime, "--no-autostart", hook.HMUX_AGENT_STATE_REPORT_SUBCOMMAND],
        input=len(data).to_bytes(4, "big") + data,
        timeout=15,
    )
    assert len(frame) == 4 + int.from_bytes(frame[:4], "big")
    return json.loads(frame[4:])


def snapshot():
    return json.loads(run("session", "snapshot", fence["session_id"], *target))


def report(request, activity, count):
    reply = send(request)
    state = snapshot()["agentRuntimeState"]
    assert reply["state"] == "completed", (provider, reply, state)
    deadline = time.monotonic() + 15
    while activity == "waiting" and state["turn_completed_count"] != count:
        assert time.monotonic() < deadline, state
        time.sleep(0.05)
        state = snapshot()["agentRuntimeState"]
    assert (state["activity"], state["turn_completed_count"]) == (
        activity,
        count,
    ), state


def waiting(request_id, attention="none", **fields):
    return {
        "schema": hook.HMUX_AGENT_STATE_REPORT_SCHEMA,
        "schemaVersion": 1,
        "expectedFence": fence,
        "report": {
            "request_id": request_id,
            "identity_only": False,
            "activity": "waiting",
            "attention": attention,
            "turn_completed": False,
            **fields,
        },
    }


# A refused start can strand a plain waiting report from another writer.
report(waiting("previous"), "waiting", "0")
# A fresh relay learns its conversation after launch. Without this report,
# even its successful exit can be filed as a failure before identity.
identity = {"provider_id": provider, "conversation_id": "peer-conversation"}
report(
    waiting("identity", identity_only=True, conversation_identity=identity),
    "waiting",
    "0",
)
report(event("first-turn"), "working", "0")
end = event("first-turn", end=True)
report(end, "waiting", "1")
report(event("second-turn"), "working", "1")
report(end, "working", "1")

# These hooks don't use observation fences. An old client must refuse a
# fenced observation without sending an unfenced idle report in its place.
before = snapshot()
observation = {
    "terminal_epoch": fence["terminal_epoch"],
    "runtime_revision": before["agentRuntimeState"]["revision"],
    "output_sequence": before["sequenceThrough"],
}
reply = send(waiting("observation", "error", expected_observation=observation))
assert (
    reply["state"] == "refused"
    and reply["payload"]["code"] == "hmux_capability_missing"
), reply
assert "agent_state_report_observation_fence_v1" in str(reply), reply
assert snapshot()["agentRuntimeState"]["activity"] == "working"

run("kill", fence["session_id"], *target, *guard, "--runtime", runtime)
