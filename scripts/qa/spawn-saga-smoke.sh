#!/bin/sh
# Spawn saga E2E smoke (test-harness-blueprint §1): drives the whole /spawn/v2
# flow against a running debug app with the fake provider, sealed off and
# spending no tokens.
#
# Before running:
#   1) the debug app runs with the fake provider injected:
#        HEBBIAN_QA_PROVIDER_BIN="$(pwd)/scripts/qa/fake-provider" pnpm tauri dev
#   2) the app's store has a local project.
# Usage:
#   sh scripts/qa/spawn-saga-smoke.sh <project-name> <project-path> [scenario-word]
#   project-path is the folder as the app's store records it.
#   scenario-word defaults to "ok", the first prompt word the fake provider scripts on.
set -eu

PROJECT="${1:?usage: spawn-saga-smoke.sh <project-name> <project-path> [scenario]}"
PROJECT_PATH="${2:?usage: spawn-saga-smoke.sh <project-name> <project-path> [scenario]}"
SCENARIO="${3:-ok}"
NAME="saga-smoke-$(date +%s)"

python3 - "$PROJECT" "$PROJECT_PATH" "$SCENARIO" "$NAME" <<'PYEOF'
import hashlib, json, os, sys, time, urllib.request

project, project_path, scenario, name = sys.argv[1:5]
srv = json.load(open(os.path.expanduser("~/.hebbian/server.json")))
base = f"http://127.0.0.1:{srv['port']}"
headers = {"Authorization": f"Bearer {srv['token']}", "Content-Type": "application/json"}

def call(method, path, body=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(base + path, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=10) as resp:
            return resp.status, json.loads(resp.read())
    except urllib.error.HTTPError as err:
        return err.code, json.loads(err.read())

prompt = f"{scenario} smoke prompt"
status, created = call("POST", "/spawn/v2", {
    "project": project, "name": name, "provider": "claude",
    "prompt": prompt, "useWorktree": True,
    "worktreePlan": {
        "branch": f"agent/{name}",
        "worktreePath": f"{project_path.rstrip('/')}/.worktrees/{name}",
        "action": "create-new-branch",
    },
})
assert status == 202 and created.get("ok"), f"spawn/v2 answered unexpectedly: {status} {created}"
receipt_id = created["receiptId"]
print(f"receiptId={receipt_id}")

deadline = time.time() + 90
final = None
while time.time() < deadline:
    _, body = call("GET", f"/spawn/{receipt_id}")
    receipt = body.get("receipt", {})
    state = receipt.get("state")
    if state in ("succeeded", "failed", "compensated", "manual_intervention_required"):
        final = receipt
        break
    time.sleep(2)
assert final, "no terminal state within 90 s"

steps = {s["step"]: s for s in final["steps"]}
evidence = steps.get("prompt_delivery", {}).get("evidence", {}).get("level")
delivery = steps.get("prompt_delivery", {}).get("delivery", {})
print(f"state={final['state']}")
for s in final["steps"]:
    print(f"  {s['step']}: {s['status']}")
print(f"evidence={evidence}")

if scenario == "ok":
    assert final["state"] == "succeeded", f"expected succeeded, got {final['state']}"
    bad = [s['step'] for s in final['steps'] if s['status'] not in ('ok', 'skipped')]
    assert not bad, f"steps that did not finish: {bad}"
    assert evidence == "written_to_pty", f"no evidence of the Host write: {evidence}"
    assert delivery.get("state") == "written_to_pty", f"unexpected delivery state: {delivery}"
    assert delivery.get("promptDigest") == "sha256:" + hashlib.sha256(prompt.encode()).hexdigest()
    assert delivery.get("promptLen") == len(prompt.encode())
    host_receipt = delivery.get("receipt", {})
    assert host_receipt.get("terminalEpoch"), f"terminal epoch missing: {host_receipt}"
    assert host_receipt.get("recordId", "").isdigit() and int(host_receipt["recordId"]) > 0
    assert host_receipt.get("inputBaselineOutputSequence", "").isdigit()
    revision = host_receipt.get("initialAgentRuntimeRevision")
    assert revision is None or (revision.isdigit() and int(revision) > 0)
print("SMOKE OK")
PYEOF
