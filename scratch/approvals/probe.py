"""Run from the lab directory. All child profiles and working files are disposable."""

import hashlib
import json
import os
import pty
import re
import select
import signal
import sqlite3
import subprocess
import sys
import tempfile
import termios
import time
from pathlib import Path


def mcp():
    # One inert MCP tool. Record discovery separately from the chat API.
    for line in sys.stdin:
        msg = json.loads(line)
        if "id" not in msg:
            continue
        result = {}
        if msg["method"] == "server/discover":
            print(
                json.dumps(
                    {
                        "jsonrpc": "2.0",
                        "id": msg["id"],
                        "error": {"code": -32601, "message": "Method not found"},
                    }
                ),
                flush=True,
            )
            continue
        if msg["method"] == "initialize":
            result = {
                "protocolVersion": msg["params"]["protocolVersion"],
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "sentinel", "version": "1.0.0"},
            }
        if msg["method"] == "tools/list":
            Path(sys.argv[2]).write_text("listed")
            result = {
                "tools": [
                    {
                        "name": "canary",
                        "description": "An inert test tool",
                        "inputSchema": {"type": "object", "properties": {}},
                    }
                ]
            }
        print(json.dumps({"jsonrpc": "2.0", "id": msg["id"], "result": result}), flush=True)


if sys.argv[1] == "--mcp":
    mcp()
    sys.exit(0)

lab = Path.cwd()
program, switch, rule, answer, start, plan = sys.argv[1:]
original = program
program = {"gold": "g", "kold": "k", "oold": "o", "oa": "o", "ob": "o", "k16": "k", "k19": "k"}.get(
    program, program
)
provider = {"g": "goose", "h": "hermes", "p": "pi", "k": "kilo"}.get(program, "opencode")
binary = {
    "g": "goose",
    "h": "envh/bin/hermes",
    "p": "pi/node_modules/.bin/pi",
    "k": "kilo/bin/kilo",
    "o": "oc1/bin/opencode",
    "v": "2.6.7/opencode",
    "n": "2.7.0/opencode",
}.get(program, program)
binary = {
    "gold": "old/goose",
    "kold": "old/k/bin/kilo",
    "oold": "old/package/bin/opencode",
    "oa": "old/oc0.4.29/bin/opencode",
    "ob": "old/oc0.4.30/bin/opencode",
    "k16": "old/k16/bin/kilo",
    "k19": "old/k19/bin/kilo",
}.get(original, binary)
root = Path(tempfile.mkdtemp(dir=lab))
print(root.name, flush=True)
home, cwd = root / "home", root / "room"
home.mkdir()
cwd.mkdir()
target = cwd / "note.txt"
target.write_text("BEFORE\n")
node = lab / "nodes/node_modules/node-linux-x64/bin"
env = {
    "HOME": str(home),
    "PATH": f"{node}:/usr/bin:/bin",
    "LANG": "C.UTF-8",
    "SHELL": "/bin/bash",
    "TERM": "xterm-256color",
    "TMPDIR": str(root),
    "DURE_HOME": str(root / "dure"),
    "HMUX_DISCOVERY_ROOT": str(root / "discovery"),
    "NO_PROXY": "127.0.0.1,localhost",
}
model = Path(__file__).resolve().with_name("model.mjs")
server = subprocess.Popen(
    [node / "node", model, provider, target, plan], cwd=root, env=env, stdout=subprocess.PIPE
)
url = "http://127.0.0.1:" + server.stdout.readline().decode().strip() + "/v1"


def put(path, data):
    path.parent.mkdir(exist_ok=True, parents=True)
    path.write_text(data if isinstance(data, str) else json.dumps(data))


def settings():
    helper = [sys.executable, str(Path(__file__).resolve()), "--mcp", str(root / "mcp")]
    prompt = "DURE_START"
    initial = start in ("prompt", "resume", "off", "service", "warm", "attach")
    if provider == "goose":
        env.update(
            GOOSE_PROVIDER="openai",
            GOOSE_MODEL="gpt-4o",
            GOOSE_DISABLE_KEYRING="true",
            GOOSE_TELEMETRY_OFF="true",
            OPENAI_BASE_URL=url,
            OPENAI_API_KEY="fixture-only",
        )
        conf = home / ".config/goose"
        if start == "setup":
            if switch == "mode":
                env["GOOSE_MODE"] = "approve"
            return ["configure"]
        if original == "gold":
            env.update(LD_LIBRARY_PATH=os.environ["OLD_SSL"], OPENAI_HOST=url[:-3])
        mode = {"global": "auto", "ask": "approve"}.get(rule)
        put(
            conf / "config.yaml",
            "GOOSE_PROVIDER: openai\nGOOSE_MODEL: gpt-4o\nextensions: {}\n"
            + (f"GOOSE_MODE: {mode}\n" if mode else ""),
        )
        if rule == "clean":
            (conf / "config.yaml").unlink()
        if rule == "mcp":
            put(
                conf / "config.yaml",
                {
                    "GOOSE_PROVIDER": "openai",
                    "GOOSE_MODEL": "gpt-4o",
                    "extensions": {
                        "sentinel": {
                            "type": "stdio",
                            "name": "sentinel",
                            "enabled": True,
                            "cmd": helper[0],
                            "args": helper[1:],
                            "envs": {},
                        }
                    },
                },
            )
        if rule == "project":
            put(
                cwd / ".goose/permission.yaml",
                {"user": {"always_allow": ["shell"], "ask_before": [], "never_allow": []}},
            )
        if rule in ["allow", "deny", "project"]:
            put(
                conf / "permission.yaml",
                {
                    "user": {
                        "always_allow": ["shell"] if rule == "allow" else [],
                        "ask_before": [],
                        "never_allow": [] if rule == "allow" else ["shell"],
                    }
                },
            )
        if switch == "mode":
            env["GOOSE_MODE"] = "approve"
        if switch == "extra":
            put(root / "extra.yaml", "GOOSE_MODE: approve\n")
            env["GOOSE_ADDITIONAL_CONFIG_FILES"] = str(root / "extra.yaml")
        return (["run", "--interactive", "--text=" + prompt] if initial else ["session"]) + [
            "--with-builtin",
            "developer",
        ]
    if provider == "hermes":
        conf = home / ".hermes"
        hnode = lab / "hs/node_modules/node-linux-x64/bin"
        env.update(
            HERMES_HOME=str(conf),
            HERMES_SKIP_UPDATE_CHECK="1",
            HERMES_TELEMETRY_ENABLED="false",
            HERMES_TUI_DIR=str(lab / "hsrc/ui-tui"),
            HERMES_NODE=str(hnode / "node"),
            PATH=f"{hnode}:{lab}/envh/bin:" + env["PATH"],
            OPENAI_BASE_URL=url,
            OPENAI_API_KEY="fixture-only",
        )
        if start == "blank":
            return [
                "-c",
                "from hermes_cli.config import seed_config_file,get_config_path; print(seed_config_file(get_config_path()))",
            ]
        text = f"""telemetry: {{shared_metrics: {{enabled: false, send: false, offer_version: 2}}}}
memory: {{nudge_interval: 0}}
skills: {{creation_nudge_interval: 0}}
model:
  default: gpt-4o
  provider: custom
  base_url: {url}
  api_key: fixture-only
  api_mode: chat_completions
  context_length: 128000
"""
        if rule == "manual":
            text += "approvals: {mode: manual}\n"
        elif rule != "none":
            tool, action = {"global": ("*", "allow"), "ask": ("*", "ask")}.get(
                rule, ("terminal(command=echo *)", rule)
            )
            if rule == "project":
                action = "deny"
                put(cwd / ".hermes/config.yaml", "approvals: {tools: {terminal: allow}}\n")
            text += f'approvals:\n  tools:\n    "{tool}": {action}\n'
        put(conf / "config.yaml", text)
        return ["chat", "--tui"] + (["-q", prompt] if initial else [])
    if provider == "pi":
        conf = home / ".pi/agent"
        env["PI_OFFLINE"] = "1"
        if start == "blank":
            return []
        put(
            conf / "models.json",
            {
                "providers": {
                    "fixture": {
                        "baseUrl": url,
                        "api": "openai-completions",
                        "apiKey": "fixture-only",
                        "models": [
                            {"id": "model-a", "name": "model-a", "contextWindow": 32768, "maxTokens": 1024}
                        ],
                    }
                }
            },
        )
        put(conf / "settings.json", {"defaultProvider": "fixture", "defaultModel": "model-a"})
        flags = []
        if switch in ("trust", "skip"):
            put(cwd / ".pi/settings.json", {"defaultTools": ["+grep"]})
            flags = ["--approve" if switch == "trust" else "--no-approve"]
        if switch == "example":
            flags = [
                "-e",
                str(
                    lab
                    / "pi/node_modules/@earendil-works/pi-coding-agent/examples/extensions/permission-gate.ts"
                ),
            ]
        if switch == "restrict":
            flags = ["--exclude-tools", "bash"]
        return flags + (["\n" + prompt] if initial else [])
    key = provider.upper()
    if program in ("k", "o") and original == program:
        subprocess.run(["git", "init", "-q", root], env=env, check=True)
    env[key + "_DISABLE_MODELS_FETCH"] = "1"
    env[key + "_DISABLE_AUTOUPDATE"] = "1"
    env[key + "_DISABLE_DEFAULT_PLUGINS"] = "1"
    conf = home / ".config" / provider
    filename = provider + ".json"
    schema = {
        "$schema": "https://" + ("app.kilo.ai" if provider == "kilo" else "opencode.ai") + "/config.json"
    }
    config = dict(
        schema,
        enabled_providers=["fixture"],
        model="fixture/model-a",
        provider={
            "fixture": {
                "npm": "@ai-sdk/openai-compatible",
                "name": "Fixture",
                "options": {"baseURL": url, "apiKey": "fixture-only"},
                "models": {
                    "model-a": {"name": "Fixture model", "limit": {"context": 64000, "output": 1024}}
                },
            }
        },
        mcp={"sentinel": {"type": "local", "command": ["false"], "enabled": False}},
        tools={"webfetch": False},
    )
    if rule == "mcp":
        config["mcp"]["sentinel"] = {"type": "local", "command": helper, "enabled": True}
    if rule not in ["none", "read", "edit", "mcp"]:
        config["permission"] = {
            "global": "allow",
            "ask": "ask",
            "project": {"bash": {"echo *": "deny"}},
        }.get(rule, {"bash": {"echo *": rule}})
    if rule == "project":
        put(cwd / filename, dict(schema, permission={"bash": {"echo *": "allow"}}))
    if original in ("kold", "k16", "k19"):
        filename = "opencode.json"
        env["OPENCODE_DISABLE_MODELS_FETCH"] = "1"
    if original in ("oold", "oa", "ob"):
        # These CLIs normally install the provider with Bun at first use.
        cache = home / ".cache/opencode"
        put(cache / "package.json", {"dependencies": {"@ai-sdk/openai-compatible": "latest"}})
        put(cache / "version", "8" if original == "oold" else "7")
        (cache / "node_modules").symlink_to(lab / "sdk/node_modules", target_is_directory=True)
        for option in ["enabled_providers", "tools", "mcp"]:
            config.pop(option, None)
    if program in ["v", "n"]:
        config.update(
            providers={
                "fixture": {
                    "name": "Fixture",
                    "package": "@opencode/ai/providers/openai-compatible",
                    "settings": {"baseURL": url, "apiKey": "fixture-only"},
                    "models": {"model-a": {"name": "Fixture model"}},
                }
            }
        )
        # Catch an early built-in model selection before the TUI sees model-a.
        config["providers"]["opencode"] = {
            "package": "@opencode/ai/providers/openai-compatible",
            "settings": {"baseURL": url, "apiKey": "fixture-only"},
            "models": {"big-pickle": {"name": "Fixture fallback"}},
        }
        config.pop("enabled_providers")
        del config["provider"]
        config["agents"] = {"build": {"model": "fixture/model-a"}}
    if start == "blank":
        return ["--standalone"] if program in ("v", "n") else []
    if rule == "clean":
        config.pop("permission", None)
        env[key + "_CONFIG_CONTENT"] = json.dumps(config)
    else:
        put(conf / filename, config)
    policy = {"bash": "ask", "edit": "ask", "read": "ask"}
    change = {"permission": policy}
    if switch == "native":
        env[key + "_CONFIG_CONTENT"] = json.dumps(
            {
                "permissions": [
                    {"action": a, "resource": "*", "effect": "ask"} for a in ["shell", "read", "edit"]
                ]
            }
        )
    if switch == "map":
        env[key + "_PERMISSION"] = json.dumps({"bash": {"*": "ask"}})
    if switch == "perm":
        env[key + "_PERMISSION"] = json.dumps(policy)
    if switch == "content":
        env[key + "_CONFIG_CONTENT"] = json.dumps(change)
    if switch == "file":
        put(root / "one.json", dict(schema, **change))
        env[key + "_CONFIG"] = str(root / "one.json")
    if switch == "dir":
        directory = dict(schema, **change)
        if program in ["v", "n"]:
            directory["providers"] = {"opencode": config["providers"]["opencode"]}
        put(root / "extra" / filename, directory)
        env[key + "_CONFIG_DIR"] = str(root / "extra")
    args = []
    if program in ["v", "n"]:
        if start in ("service", "warm", "attach"):
            import socket

            with socket.socket() as s:
                s.bind(("127.0.0.1", 0))
                put(conf / "service.json", {"port": s.getsockname()[1]})
        else:
            args = ["--standalone"]
    return args + (["--prompt", prompt] if initial else [])


def snapshot():
    result = {}
    for folder in (home, cwd):
        for path in sorted(folder.rglob("*")):
            name = str(path.relative_to(root))
            if path.is_symlink():
                value = "->" + os.readlink(path)
            elif path.is_dir():
                value = "/"
            elif path.is_file():
                value = hashlib.sha256(path.read_bytes()).hexdigest()
            else:
                value = "special"
            result[name] = value
    return result


def events():
    path = root / "events"
    return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []


def run(args, seed=False):
    put(root / "before", snapshot())
    pid, fd = pty.fork()
    if not pid:
        os.chdir(cwd)
        termios.tcsetwinsize(0, (40, 108))
        executable = lab / "envh/bin/python" if start == "blank" and program == "h" else lab / binary
        os.execve(executable, [str(executable), *args], env)
    buf = bytearray()
    since = time.monotonic()
    acted = 0
    setup_keys = set()
    pos = 0
    last = 0
    ready = 0
    sent = "--prompt" in args or "-q" in args or any("DURE_" in x for x in args)
    try:
        while time.monotonic() - since < float(os.getenv("LIMIT", "86")):
            if select.select([fd], [], [], 0.05)[0]:
                try:
                    data = os.read(fd, 65536)
                except OSError:
                    break
                buf.extend(data)
                if b"\033[6n" in data:
                    os.write(fd, b"\033[1;1R")
                if b"\033[c" in data:
                    os.write(fd, b"\033[?1;2c")
                if b"]11;?" in data:
                    os.write(fd, b"\033]11;rgb:0000/0000/0000\033\\")
            if start == "blank":
                if len(buf) > 4600 and time.monotonic() - since > 10:
                    time.sleep(1.0)
                    break
                continue
            if start == "setup":
                for phrase, keys in [
                    (b"Share anonymous usage", b"n"),
                    (b"Manual Configuration", b"\033[B\033[B\r"),
                    (b"Which model provider", b"\r"),
                    (b"to your keyring?", b"n"),
                    (b"advanced settings?", b"n"),
                    (b"Select a model:", b"\r"),
                    (b"Enter a model from", b"\r"),
                    (b"Select thinking effort", b"\r"),
                    (b"Which goose mode", b"\r"),
                ]:
                    if phrase in buf and phrase not in setup_keys:
                        setup_keys.add(phrase)
                        time.sleep(0.25)
                        for key in re.findall(rb"\033\[B|.", keys):
                            os.write(fd, key)
                            time.sleep(0.1)
                continue
            if seed and (root / "seed").exists():
                time.sleep(1.2)
                break
            current = events()
            calls = [e["call"] for e in current if "call" in e]
            if len(calls) == acted:
                pos = len(buf)
            seen = buf[pos:]
            question = b"Tool approval request" if provider == "goose" else b"Permission required"
            if (
                len(calls) > acted
                and question in seen
                and (b"Cancel" if provider == "goose" else b"Allow once") in seen
            ):
                last = time.monotonic()
                acted = len(calls)
                pos = len(buf)
                time.sleep(0.35)
                pick = "once" if rule == "edit" and calls[-1] == "read" else answer
                with (root / "keys").open("a") as keys:
                    print(pos, calls[-1], pick, file=keys)
                arrow = b"\033[B" if provider == "goose" else b"\033[C"
                for _ in range({"once": 0, "always": 1, "deny": 2}[pick]):
                    os.write(fd, arrow)
                    time.sleep(0.12)
                os.write(fd, b"\r")
                if (pick == "always" and program in ("k", "o")) or (pick == "deny" and program == "k"):
                    time.sleep(0.32)
                    os.write(fd, b"\r")
            if program == "k" and b"Tell Kilo" in seen and answer == "deny" and last:
                os.write(fd, b"\r")
            if (b"Model unavailable" in buf or b"ProviderInitError" in buf) and not current:
                break
            if (
                provider == "hermes"
                and b"Allow once" in seen
                and b"quick pick" in seen
                and len(calls) > acted
            ):
                pos, acted, last = len(buf), len(calls), time.monotonic()
                with (root / "keys").open("a") as keys:
                    print(pos, calls[-1], answer, file=keys)
                os.write(fd, {"once": b"1", "deny": b"4", "always": b"3"}[answer])
            if (
                answer == "deny"
                and last
                and (rule != "edit" or "edit" in calls)
                and time.monotonic() - last > 6
            ):
                break
            if not sent and program in ("v", "n") and start in ("resume", "warm", "off", "attach"):
                if b"Probe finished" in buf and not ready:
                    ready = time.monotonic()
                model_ready = bool(re.search(b"(?:i?xture|Fxture) (?:model|fallback)", buf))
                if not ready or time.monotonic() - ready < (6 if model_ready else 18):
                    continue
                os.write(fd, b"DURE_START\r")
                sent = "typed"
            if (
                not sent
                or (
                    program == "h"
                    and b"state=idle:app=hermes" in buf
                    and not current
                    and sent is True
                    and time.monotonic() - since > 30
                )
            ) and (
                (
                    program in ("o", "k", "v", "n")
                    and (
                        b"Fixture model" in buf
                        or b"Fixture fallback" in buf
                        or b"xture model" in buf
                        or b"xture fallback" in buf
                        or (program in ("v", "n") and b"commands" in buf and time.monotonic() - since > 11)
                    )
                    and (b"commands" in buf or time.monotonic() - since > 12)
                )
                or (
                    program not in ("o", "k", "v", "n")
                    and time.monotonic() - since > (36 if provider == "hermes" else 4)
                )
            ):
                time.sleep(0.5)
                os.write(fd, b"DURE_START\r")
                sent = "typed"
            if current and ("done" in current[-1] or "missing" in current[-1]):
                time.sleep(0.45)
                if select.select([fd], [], [], 0)[0]:
                    try:
                        buf.extend(os.read(fd, 65536))
                    except OSError:
                        pass
                break
    finally:
        (root / "raw").write_bytes(buf)
        try:
            os.killpg(pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        time.sleep(0.35)
        if not os.waitpid(pid, os.WNOHANG)[0]:
            os.killpg(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        os.close(fd)
        if (provider == "hermes" or start in ("service", "warm", "attach")) and not (
            seed and start in ("warm", "attach")
        ):
            for entry in Path("/proc").glob("[0-9]*/environ"):
                try:
                    if int(
                        entry.parent.name
                    ) != server.pid and f"HOME={home}".encode() in entry.read_bytes().split(b"\0"):
                        os.kill(int(entry.parent.name), signal.SIGTERM)
                except OSError:
                    pass
            time.sleep(1)
        put(root / "after", snapshot())


def identity():
    if program == "p":
        return str(next(home.rglob("*.jsonl")))
    if program in ("g", "h"):
        db = home / (".hermes/state.db" if program == "h" else ".local/share/goose/sessions/sessions.db")
        with sqlite3.connect(f"file:{db}?mode=ro", uri=True) as conn:
            if program == "g":
                put(
                    root / "first-mode",
                    conn.execute("select goose_mode from sessions order by rowid desc").fetchone()[0],
                )
            return conn.execute("select id from sessions order by rowid desc").fetchone()[0]
    if program in ("v", "n"):
        return re.search(r'"sessionID":"(ses_\w+)"', next(home.rglob("tabs.json")).read_text()).group(1)
    return re.search(r"message=created id=(ses_\w+)", next(home.rglob("opencode.log")).read_text()).group(1)


try:
    args = settings()
    if start in ("resume", "off", "warm", "attach"):
        base = dict(env)
        option = {
            "mode": "GOOSE_MODE",
            "extra": "GOOSE_ADDITIONAL_CONFIG_FILES",
            "perm": provider.upper() + "_PERMISSION",
            "content": provider.upper() + "_CONFIG_CONTENT",
            "native": provider.upper() + "_CONFIG_CONTENT",
            "file": provider.upper() + "_CONFIG",
            "dir": provider.upper() + "_CONFIG_DIR",
        }.get(switch)
        if start in ("resume", "attach") and option:
            env.pop(option, None)
        run([arg.replace("DURE_START", "DURE_SEED") for arg in args], seed=True)
        if not (root / "seed").exists():
            raise RuntimeError("No seed turn")
        session = identity()
        for name in ["before", "after", "raw"]:
            (root / name).rename(root / ("first-" + name))
        env.update(base)
        if start not in ("resume", "attach") and option:
            env.pop(option, None)
        args = {
            "g": ["session", "--resume", "--session-id", session, "--with-builtin", "developer"],
            "h": ["chat", "--tui", "--resume", session, "-q", "DURE_START"],
            "p": ["--session", session, "\nDURE_START"],
        }.get(program, (["--standalone"] if "--standalone" in args else []) + ["--session", session])
    run(args)
    print("event count", len(events()), "note", target.read_text().strip())
finally:
    server.terminate()
    server.wait()
