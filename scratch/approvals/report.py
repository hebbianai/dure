"""Run in the lab after probe.py. Only publish redacted summaries and hash manifests."""

import hashlib
import json
import os
import re
import shutil
import sqlite3
import tempfile
from pathlib import Path

out = Path(__file__).resolve().parent
known = {}
filenames = {}
runs, paths, tools, excerpts = [], [], {}, []
escapes = re.compile(r"\x1b(?:\[[0-9:;?<>!]*[ -/]*[@-~]|[\]P_].*?(?:\x07|\x1b\\))", re.DOTALL)


def plain(b):
    return escapes.sub("", b.decode(errors="replace")).replace("\r", "\n")


def clean(text):
    text = text.replace(str(root.resolve()), "$LAB").replace(str(Path.cwd()), "$LAB_PARENT")
    text = text.replace("$LAB/home/", "$HOME/")
    text = text.replace(os.uname().nodename, "HOST")
    text = re.sub(r"--[^/]*?" + root.name + r"-+room--", "PROJECT", text)
    text = re.sub(r"tmp[a-z0-9_]{8}", "TEMP", text)
    text = re.sub(r"ses_[a-zA-Z0-9]+", "SESSION", text)
    text = re.sub(r"[\x00-\x1f\u2800-\u28ff■⬝]+", " ", text)
    text = re.sub(r"(?:/…/|…/|…)[^ ]*/room", "$ROOM", text)
    text = re.sub(r"(?:[^ ]*/)?(?:workspace|approvals-lab)/[^ ]+", "$ROOM", text)
    return " ".join(text.split())


def dbrows(path, query):
    # A reader can change SQLite shared memory. Work on copies after snapshotting.
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        for file in path.parent.glob(path.name + "*"):
            if file.is_file():
                shutil.copy(file, tmp)
        db = sqlite3.connect(Path(tmp) / path.name)
        try:
            return db.execute(query).fetchall()
        finally:
            db.close()


def manifest(label, first=""):
    before, after = (json.loads((root / (first + k)).read_text()) for k in ("before", "after"))

    def digest(tree):
        return hashlib.sha256(json.dumps(tree, sort_keys=True).encode()).hexdigest()

    paths.append(f"[{label}] {len(before)} {digest(before)} -> {len(after)} {digest(after)}")
    for path in sorted(before.keys() | after.keys()):
        a, b = before.get(path, "-"), after.get(path, "-")
        name = clean(path)
        row = (name, clean(a), clean(b) if b != a else "=")
        if row in known:
            paths.append("@" + str(known[row]))
        else:
            parent, _, basename = name.rpartition("/")
            if name in filenames:
                key = "^" + str(filenames[name])
            elif parent in filenames:
                key = "^" + str(filenames[parent]) + "/" + basename
            else:
                key = name
            paths.append("\t".join([key, *row[1:]]))
            known[row] = len(paths) + 1
            filenames.setdefault(name, len(paths) + 1)
    return before, after


def record():
    case = log.stem
    program, _switch, rule, _answer, start = case.split("-")

    def contents(name):
        return (root / name).read_text() if (root / name).exists() else ""

    events = [json.loads(s) for s in contents("events").splitlines()]
    data = (root / "raw").read_bytes()
    keys = [line.split() for line in contents("keys").splitlines()]

    if (root / "first-after").exists():
        manifest(case + "/seed", "first-")
    before, after = manifest(case)
    current = [x["call"] for x in events if "call" in x]
    sent = [step for offset, step, choice in keys]
    results = [
        clean(json.loads(e["output"]) if len(e["output"]) < 350 else e["output"])[:105]
        for e in events
        if "output" in e
    ]
    if events and "names" in events[0]:
        names = ",".join(events[0]["names"])
        tools.setdefault(names, "T" + str(len(tools) + 1))
        profile = events[0]["model"] + "/" + tools[names]
    else:
        profile = "-"
    notes = []
    if rule == "mcp":
        notes.append("discovery=" + (contents("mcp") or "unobserved"))
    if program == "g":
        db = root / "home/.local/share/goose/sessions/sessions.db"
        if db.exists():
            modes = dbrows(db, "select goose_mode from sessions")
            if modes:
                notes.append("db.mode=" + str(modes[0][0]))
        if (root / "first-after").exists():
            notes.append(
                "seed.mode=" + contents("first-mode").strip() if contents("first-mode") else "seeded"
            )
        cfg = contents("home/.config/goose/config.yaml")
        mode = re.search(r"^GOOSE_MODE:\s*(\S+)", cfg, re.MULTILINE)
        notes.append("file.mode=" + (mode[1] if mode else "-"))
        file = "home/.config/goose/permission.yaml"
        if file in after and before.get(file) != after[file]:
            notes.append(clean(contents(file)))
    if program == "h":
        path = "home/.hermes/config.yaml"
        notes.append(
            "profile="
            + (
                "absent"
                if path not in after
                else "same"
                if before.get(path) == after[path]
                else "changed"
                if path in before
                else "created"
            )
        )
        if start == "blank":
            notes.append(
                "approvals key=" + str(bool(re.search("^approvals:", contents(path), re.MULTILINE)))
            )
        if "command_allowlist:" in contents(path):
            notes.append("has command_allowlist")
    if program == "p":
        path = "home/.pi/agent/settings.json"
        notes.append(
            "profile="
            + (
                "absent"
                if path not in after
                else "same"
                if before.get(path) == after[path]
                else "changed"
                if path in before
                else "created"
            )
        )
    if program in ("oa", "ob", "oold"):
        logged = any(
            'permission={"bash":"ask"' in p.read_text(errors="ignore")
            for p in (root / "home/.local/share/opencode/log").glob("*.log")
        )
        notes.append("ask in logged config=" + str(logged))
    if program in ["k", "o", "v", "n"]:
        name = "kilo" if program == "k" else "opencode"
        path = "home/.config/" + name + "/" + name + ".json"
        if path not in after and path + "c" in after:
            path += "c"
        if start == "blank" and path not in after:
            notes.append("profile=absent")
        if path in after:
            cfg = json.loads(contents(path))
            notes.append(
                "profile="
                + (
                    "same"
                    if before.get(path) == after[path]
                    else "changed"
                    if path in before
                    else "created"
                )
            )
            notes.append("mcp=" + ("present" if "sentinel" in cfg.get("mcp", {}) else "absent"))
            if before.get(path) != after[path]:
                notes.append("permission=" + json.dumps(cfg.get("permission")))
        if program == "k":
            configs = {
                p.read_text() for p in (root / "home/.local/state/kilo-sandbox-policy").rglob("*.json")
            }
            if configs:
                notes.append("sandbox=" + ",".join(sorted(configs)))
        if program in ("v", "n"):
            db = root / "home/.local/share/opencode/opencode.db"
            if start in ("warm", "attach", "service"):
                notes.append(
                    "service_starts="
                    + str(
                        contents("home/.local/share/opencode/log/opencode.log").count(
                            'message="background service starting"'
                        )
                    )
                )
            if db.exists():
                notes.append(
                    "saved="
                    + clean(str(dbrows(db, "select action,resource from permission order by action")))
                )
    delta = (
        len(after.keys() - before.keys()),
        sum(before[p] != after[p] for p in after.keys() & before.keys()),
        len(before.keys() - after.keys()),
    )
    if start in ("setup", "blank"):
        state = "setup"
    elif not events:
        state = "no model"
    elif events[-1].get("missing"):
        state = "tool missing"
    elif events[-1].get("done"):
        state = "done"
    else:
        state = "no followup"
    runs.append(
        "\t".join(
            (
                case,
                profile,
                ",".join(current) or "-",
                ",".join(sent) or "-",
                state,
                contents("room/note.txt").strip(),
                "/".join(map(str, delta)),
                " | ".join(results) or "-",
                clean(" ".join(notes)) or "-",
            )
        )
    )
    screen = clean(plain(data))
    if start == "setup":
        prompts = re.findall(
            r"Which goose mode.{1,370}?(?:modification enabled|└ Set to Auto Mode)", screen
        )
        if not prompts:
            prompts = re.findall(r"Configuration saved successfully to .{1,70}?yaml", screen)
    elif start == "blank":
        return
    elif not events:
        prompts = re.findall(
            r"Model unavailable|ProviderInitError|Connect a provider|[Uu]nrecognized .{0,70}|[Ii]nvalid [^┃]{0,70}|[Ee]rror: .{0,90}",
            screen,
        )[:1]
    elif rule not in ("none", "ask") or not keys or start != "prompt":
        return
    elif program == "g":
        prompts = re.findall(
            r"Tool approval request.{1,320}?Cancel └|◇ Goose would.{0,70}?│ (?:Allow|Always Allow|Deny) │",
            screen,
        )
    elif program == "h":
        prompts = re.findall(r"⚠ approval required.{1,520}?Esc/Ctrl\+C deny", screen)
    else:
        prompts = re.findall(
            r"Permission required .{0,255}?Allow once .{1,95}?enter confirm|This will (?:always )?allow .{1,150}?(?:Confirm Cancel|project\.-\*|project\.)|Reject permission.{0,80}?confirm|· approved by you|· interrupted",
            screen,
        )
    if prompts:
        rows = [re.sub(r"(?:[│┃║█▀└] *)+", "\n", p).strip() for p in prompts]
        excerpts.append(
            case
            + "\n"
            + "\n".join(
                line.strip() for row in dict.fromkeys(rows) for line in row.splitlines() if line.strip()
            )
        )


for log in sorted(Path.cwd().glob("*-*-*-*-*.log")):
    if not log.stat().st_size:
        continue
    root = Path(log.read_text().splitlines()[0])
    if (root / "after").exists() and (root / "raw").exists():
        record()
for file, lines in {
    "runs.tsv": [
        "case\tmodel/tools\trequested\tquestions\tturn\tnote\tadded/changed/removed\ttool replies (prefixes)\tpersistence",
        *runs,
    ],
    "files.tsv": ["path\tbefore\tafter", *paths],
    "screens.txt": [entry + "\n" for entry in excerpts],
    "tools.tsv": [k + "\t" + v for v, k in tools.items()],
}.items():
    text = "\n".join(lines).rstrip() + "\n"
    print(file, len(lines), len(text.encode()))
    assert not re.search(
        r"/workspace/|/home/|/root/|/tmp/|Bearer |fixture-only|https?://|[\x00-\x08\x0b-\x1f]", text
    ), file
    (out / file).write_text(text)
