#!/bin/bash
# Copy this file into your project, set the machine below, and reference it
# from dure.environments.json. Each environment is one directory on that
# machine, named from Dure's preallocated ID; destroy deletes only that
# directory.
set -euo pipefail
exec python3 - <<'PY'
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import tempfile

# The machine to use: its address, port and account.
HOST = "build.example.com"
PORT = 22
USER = "developer"
# An absolute path to a private key, used without your SSH config, or None to
# use your SSH agent and config, where HOST may also be a Host alias.
KEY_PATH = None

instance_id = os.environ["DURE_ENVIRONMENT_ID"]
if not re.fullmatch(r"env-[0-9a-f]{64}", instance_id):
    raise SystemExit("Invalid Dure instance ID")
name = "dure-" + instance_id[4:28]
action = os.environ["DURE_ENVIRONMENT_ACTION"]
log_dir = Path.home() / ".dure-ssh-host-logs"
log_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
log_path = log_dir / (name + ".log")
log_fd = os.open(log_path, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
with os.fdopen(log_fd, "ab") as log:
    def ssh(command, *, capture=False, input=None):
        # The machine's host key must already be in your known_hosts: connect
        # once with ssh yourself first.
        identity = ["-i", KEY_PATH, "-o", "IdentitiesOnly=yes"] if KEY_PATH else []
        return subprocess.run(["ssh", "-o", "BatchMode=yes", *identity, "-p", str(PORT), "-l", USER,
                               "--", HOST, command],
                              check=True, input=input, stdout=subprocess.PIPE if capture else log,
                              stderr=log).stdout

    # Every path below is under this directory of the remote user's home.
    directory = "dure-environments/" + name
    if action == "destroy":
        ssh("rm -rf -- \"$HOME\"/" + shlex.quote(directory))
        raise SystemExit(0)
    if action != "create":
        raise SystemExit("This recipe has no suspend or resume")

    home = ssh("printf '%s' \"$HOME\"", capture=True).decode()
    if not home.startswith("/"):
        raise SystemExit("The remote home is not an absolute path")
    root = home.rstrip("/") + "/" + directory
    project = root + "/project"
    # Transfer committed Git history without exposing the local home or credentials.
    with tempfile.TemporaryDirectory(prefix="dure-ssh-bundle-") as temporary:
        bundle = Path(temporary) / "project.bundle"
        subprocess.run(["git", "-C", os.environ["DURE_PROJECT_PATH"], "bundle", "create", str(bundle), "HEAD"],
                       check=True, stdout=log, stderr=log)
        ssh("mkdir -p " + shlex.quote(root) + " && cat > " + shlex.quote(root + "/project.bundle"),
            input=bundle.read_bytes())
    ssh("set -e; if [ ! -d " + shlex.quote(project + "/.git") + " ]; then "
        "git init -q " + shlex.quote(project) + "; "
        "git -C " + shlex.quote(project) + " fetch -q " + shlex.quote(root + "/project.bundle") + " HEAD; "
        "git -C " + shlex.quote(project) + " checkout -q -B main FETCH_HEAD; fi; "
        "rm -f " + shlex.quote(root + "/project.bundle"))
    connection = {"host": HOST, "port": PORT, "user": USER, "projectRoot": project}
    if KEY_PATH:
        connection["keyPath"] = KEY_PATH
    print(json.dumps({"schemaVersion": 1, "resourceId": name, "connection": connection,
                      "userData": {"logPath": str(log_path)}}))
PY
