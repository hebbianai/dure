"""Generate a disposable HOME for desktop conversation reader measurements."""

import argparse
import datetime
import json
import os
from pathlib import Path
import uuid

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("home", type=Path, help="new directory, must not exist")
parser.add_argument("--file-mib", type=int, default=3052)
parser.add_argument("--line-mib", type=int, default=200)
parser.add_argument("--small", type=int, default=24500, help="small files per provider")
parser.add_argument("--all-recent", action="store_true", help="otherwise 55 recent files per provider")
args = parser.parse_args()
args.home.mkdir()
now = datetime.datetime.now(datetime.timezone.utc)
stamp = now.isoformat().replace("+00:00", "Z")
old = now.timestamp() - 7 * 86400


def record(kind, **fields):
    return (json.dumps(dict(timestamp=stamp, type=kind, **fields)) + "\n").encode()


for provider, folder in [
    ("claude", ".claude/projects/-work"),
    ("codex", ".codex/sessions/2026/01/01"),
]:
    root = args.home / folder
    root.mkdir(parents=True)

    def path(index):
        name = str(uuid.UUID(int=index))
        if provider == "codex":
            name = "rollout-2026-01-01T00-00-00-" + name
        return root / (name + ".jsonl")

    def header(index):
        key = str(uuid.UUID(int=index))
        if provider == "claude":
            return record("user", cwd="/work", uuid=key, message={"content": "Review the patch"})
        return record("session_meta", payload={"id": key, "session_id": key, "cwd": "/work"})

    if provider == "claude":
        usage = record("assistant", message={"id": "answer", "content": "Done",
                       "usage": {"input_tokens": 17, "output_tokens": 5}})
        tool = record("user", message={"content": [{"type": "tool_result", "content": "x" * 16384}]})
    else:
        usage = record("event_msg", payload={"type": "token_count",
                       "info": {"last_token_usage": {"input_tokens": 17, "output_tokens": 5}}})
        tool = record("response_item", payload={"type": "function_call_output", "output": "x" * 16384})

    for index in range(3, args.small + 3):
        small = path(index)
        small.write_bytes(header(index) + usage)
        if index >= 55 and not args.all_recent:
            os.utime(small, (old, old))

    with path(0).open("wb") as output:
        output.write(header(0))
        while output.tell() < args.file_mib * 2**20:
            output.write(tool)
        output.write(usage)

    # One record with a large string before the information the reader needs.
    for index, line in [(1, header(1)), (2, usage)]:
        with path(index).open("wb") as output:
            output.write(b'{"padding":"')
            block = b"x" * 2**20
            for _ in range(args.line_mib):
                output.write(block)
            output.write(b'",' + line[1:])
