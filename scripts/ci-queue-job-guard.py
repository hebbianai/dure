#!/usr/bin/env python3
"""Install root-owned outside the runner directory; call from its pre-job hook.

GitHub's JobHookProvider supplies an empty environment plus runner-owned contexts,
not the workflow's env map. Keep that property when upgrading the runner. The
event name alone is insufficient: validate the server's webhook payload too.
"""
import json
import os
import sys


def trusted_job(context, event):
    repository = "hebbianai/dure"
    if context.get("GITHUB_REPOSITORY") != repository:
        return False
    if event.get("repository", {}).get("full_name") != repository:
        return False
    if "pull_request" in event:
        return False
    name = context.get("GITHUB_EVENT_NAME")
    ref = context.get("GITHUB_REF", "")
    sha = context.get("GITHUB_SHA")
    if not sha:
        return False
    if name == "merge_group":
        group = event.get("merge_group", {})
        return (event.get("action") == "checks_requested"
                and group.get("base_ref") == "refs/heads/main"
                and ref.startswith("refs/heads/gh-readonly-queue/main/")
                and group.get("head_ref") == ref
                and group.get("head_sha") == sha)
    if name == "push":
        return (ref == event.get("ref") == "refs/heads/main"
                and event.get("after") == sha
                and event.get("deleted") is False
                and "merge_group" not in event)
    return False


if __name__ == "__main__":
    try:
        with open(os.environ["GITHUB_EVENT_PATH"], encoding="utf-8") as source:
            allowed = trusted_job(os.environ, json.load(source))
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        allowed = False
    # Do not print caller-supplied values or the machine's identity into public logs.
    print("Queue runner admission: " + ("trusted job accepted" if allowed else "job rejected"))
    sys.exit(0 if allowed else 1)
