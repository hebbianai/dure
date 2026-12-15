#!/bin/bash
# Copy this file into your project and reference it from dure.environments.json.
# This recipe uses only Docker containers named from Dure's preallocated ID.
set -euo pipefail
exec python3 - <<'PY'
import json
import os
from pathlib import Path
import re
import shutil
import socket
import subprocess
import tempfile
import time

# Shared by every environment from this recipe; `docker image rm` it when done.
IMAGE = "dure-environment-ssh:ubuntu-24.04"
# Host keys are made when a container first starts, so no two share one.
DOCKERFILE = b"""FROM ubuntu:24.04
RUN apt-get update \\
 && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends ca-certificates git openssh-server \\
 && rm -rf /var/lib/apt/lists/* /etc/ssh/ssh_host_* \\
 && useradd --create-home --shell /bin/bash dure \\
 && usermod --password '*' dure \\
 && mkdir -p /run/sshd
"""
START = (
    "set -e; install -d -m 700 -o dure -g dure /home/dure/.ssh; "
    "printf '%s\\n' \"$AUTHORIZED_KEY\" > /home/dure/.ssh/authorized_keys; "
    "chown dure:dure /home/dure/.ssh/authorized_keys; chmod 600 /home/dure/.ssh/authorized_keys; "
    "ssh-keygen -A; exec /usr/sbin/sshd -D -e -o AllowUsers=dure -o PermitRootLogin=no "
    "-o PasswordAuthentication=no -o KbdInteractiveAuthentication=no"
)

instance_id = os.environ["DURE_ENVIRONMENT_ID"]
if not re.fullmatch(r"env-[0-9a-f]{64}", instance_id):
    raise SystemExit("Invalid Dure instance ID")
name = "dure-" + instance_id[4:28]
action = os.environ["DURE_ENVIRONMENT_ACTION"]
# Dure runs each lifecycle script in this environment's private, persistent
# working directory; its SSH key lives there.
key_dir = Path.cwd() / "ssh"
key_path = key_dir / "id_ed25519"
log_dir = Path.home() / ".dure-docker-logs"
log_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
log_path = log_dir / (name + ".log")
log_fd = os.open(log_path, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
with os.fdopen(log_fd, "ab") as log:
    def run(args, *, capture=False, input=None, check=True):
        return subprocess.run(args, check=check, input=input, stdout=subprocess.PIPE if capture else log,
                              stderr=log)

    def exists():
        # Fails when Docker can't be reached, so destroy never takes that for "gone".
        return bool(run(["docker", "ps", "--all", "--quiet", "--filter", "label=dev.dure.environment=" + instance_id],
                        capture=True).stdout.strip())

    if action == "destroy":
        if exists():
            run(["docker", "rm", "--force", "--volumes", name])
        shutil.rmtree(key_dir, ignore_errors=True)
        raise SystemExit(0)
    if action == "suspend":
        run(["docker", "stop", name])
        raise SystemExit(0)
    if action not in ("create", "resume"):
        raise SystemExit("Unknown lifecycle action")
    if action == "resume" and not exists():
        raise SystemExit("Owned container no longer exists")

    if action == "create" and not exists():
        run(["docker", "build", "--tag", IMAGE, "-"], input=DOCKERFILE)
        key_dir.mkdir(mode=0o700, exist_ok=True)
        if not key_path.exists():
            run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", name, "-f", str(key_path)])
        # Pin the loopback port so suspend and resume keep the same SSH address.
        with socket.socket() as port_reservation:
            port_reservation.bind(("127.0.0.1", 0))
            port = port_reservation.getsockname()[1]
        run(["docker", "run", "--detach", "--init", "--name", name, "--hostname", name,
             "--label", "dev.dure.environment=" + instance_id,
             "--publish", f"127.0.0.1:{port}:22",
             "--env", "AUTHORIZED_KEY=" + key_path.with_suffix(".pub").read_text().strip(),
             IMAGE, "bash", "-c", START])
    else:
        run(["docker", "start", name])
    port = int(run(["docker", "inspect", "--format",
                    '{{(index (index .HostConfig.PortBindings "22/tcp") 0).HostPort}}', name],
                   capture=True).stdout.decode().strip())

    # Docker accepts on the published port before sshd listens; wait for its banner.
    deadline = time.monotonic() + 60
    while True:
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=5) as probe:
                if probe.recv(4).startswith(b"SSH-"):
                    break
        except OSError:
            pass
        if time.monotonic() > deadline:
            raise SystemExit("sshd did not start in the container")
        time.sleep(0.5)

    if action == "create":
        # Transfer committed Git history without exposing the host home or credentials.
        with tempfile.TemporaryDirectory(prefix="dure-docker-bundle-") as temporary:
            bundle = Path(temporary) / "project.bundle"
            run(["git", "-C", os.environ["DURE_PROJECT_PATH"], "bundle", "create", str(bundle), "HEAD"])
            bundle.chmod(0o644)
            run(["docker", "cp", str(bundle), name + ":/tmp/dure-project.bundle"])
        run(["docker", "exec", "--user", "dure", name, "bash", "-c",
             "set -e; if [ ! -d /home/dure/project/.git ]; then "
             "git init -q /home/dure/project; "
             "git -C /home/dure/project fetch -q /tmp/dure-project.bundle HEAD; "
             "git -C /home/dure/project checkout -q -B main FETCH_HEAD; fi"])
        run(["docker", "exec", name, "rm", "-f", "/tmp/dure-project.bundle"])
    print(json.dumps({
        "schemaVersion": 1, "resourceId": name,
        "connection": {"host": "127.0.0.1", "port": port, "user": "dure",
                       "keyPath": str(key_path), "projectRoot": "/home/dure/project"},
        "userData": {"logPath": str(log_path)}
    }))
PY
