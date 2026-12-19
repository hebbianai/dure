#!/usr/bin/env python3
"""The commands of gui.swift for a rehearsal on Linux: the app's accessibility
tree over AT-SPI, xdotool for the pointer and keys, tesseract for painted text."""
import json, re, subprocess, sys, time

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi  # noqa: E402

args = sys.argv[1:]
ROLES = {"push button": "AXButton", "button": "AXButton", "toggle button": "AXButton", "radio button": "AXRadioButton"}


def run(*command):
    return subprocess.run(command, check=True, capture_output=True, text=True, timeout=60).stdout


def emit(value):
    print(json.dumps(value))


def window(pid):
    boxes = []
    for found in run("xdotool", "search", "--onlyvisible", "--pid", str(pid)).split():
        # xdotool's own geometry counts the window manager's title bar twice.
        shape = run("xwininfo", "-id", found)
        x, y, width, height = (int(re.search(rf"{name}:\s+(-?\d+)", shape).group(1))
                               for name in ("Absolute upper-left X", "Absolute upper-left Y", "Width", "Height"))
        boxes.append({"id": int(found), "x": x, "y": y, "width": width, "height": height})
    return max(boxes, key=lambda box: box["width"] * box["height"])


def tree(pid):
    origin = window(pid)
    desktop = Atspi.get_desktop(0)
    apps = [desktop.get_child_at_index(index) for index in range(desktop.get_child_count())]
    pending = [app for app in apps if app and app.get_process_id() == pid]
    found, visited = [], 0
    while pending and visited < 12000:
        element = pending.pop()
        visited += 1
        try:
            count = element.get_child_count()
            role = element.get_role_name()
            name, help_text, text = element.get_name() or "", element.get_description() or "", ""
            if element.get_text_iface():
                text = Atspi.Text.get_text(element, 0, 400).replace("\ufffc", "").strip()
            if name or text or help_text:
                box = element.get_component_iface() and Atspi.Component.get_extents(element, Atspi.CoordType.WINDOW)
                states = element.get_state_set()
                if box and box.width > 0 and box.height > 0:
                    left, top = origin["x"] + box.x, origin["y"] + box.y
                    found.append({"role": ROLES.get(role, role), "title": name, "label": "", "value": text, "help": help_text,
                                  "enabled": states.contains(Atspi.StateType.ENABLED), "left": left, "top": top,
                                  "x": left + box.width / 2, "y": top + box.height / 2, "width": box.width, "height": box.height})
            pending.extend(child for child in (element.get_child_at_index(index) for index in reversed(range(count))) if child)
        except Exception:  # an element that went away while it was read
            continue
    return found


def read_text(image, mode, strip):
    """The text lines of one area (left, width, top, height), in screen points."""
    scale, (left, width, top, height) = 3, strip
    run("convert", image, "-crop", f"{width}x{height}+{left}+{top}", "+repage", "-resize", f"{scale * 100}%", "/tmp/ocr.png")
    words = {}
    for line in run("tesseract", "/tmp/ocr.png", "-", "--psm", mode, "tsv").splitlines()[1:]:
        cell = line.split("\t")
        if len(cell) > 11 and cell[11].strip():
            x, y, w, h = (int(value) / scale for value in cell[6:10])
            words.setdefault(tuple(cell[1:5]), []).append((cell[11], left + x, top + y, w, h))
    return list(words.values())


def ocr(image, pattern):
    # Small painted text comes back with stray spaces and capitals.
    wanted = re.sub(r"\s", "", pattern).lower()
    whole = (0, 1600, 0, 1000)
    strips = [(300, 240, 240, 600), (360, 600, 0, 1000), (940, 660, 0, 1000)]
    for mode, strip in [("6", whole), ("11", whole), *(("11", strip) for strip in strips)]:
        hits = []
        for line in read_text(image, mode, strip):
            text = " ".join(word[0] for word in line)
            found = re.search(wanted, re.sub(r"\s", "", text).lower())
            if found:
                hit = [word for word in line if re.search(wanted, word[0].lower())] or line
                left, right = hit[0][1], hit[-1][1] + hit[-1][3]
                hits.append({"text": found.group(0), "line": text, "x": (left + right) / 2, "y": hit[0][2] + hit[0][4] / 2,
                             "width": right - left, "height": hit[0][4]})
        if hits:
            return hits
    return []


command = args[0]
if command == "access":
    emit({"atspi": Atspi.init()})
elif command == "display":
    width, height = run("xdotool", "getdisplaygeometry").split()
    emit({"width": int(width), "height": int(height)})
elif command == "front":
    run("xdotool", "windowactivate", str(window(int(args[1]))["id"]))
elif command == "window":
    emit(window(int(args[1])))
elif command == "tree":
    emit(tree(int(args[1])))
elif command == "click":
    run("xdotool", "mousemove", *[str(round(float(value))) for value in args[1:3]])
    time.sleep(0.2)
    run("xdotool", "click", "3" if "right" in args else "1")
elif command == "cmdclick":
    at = [str(round(float(value))) for value in args[1:3]]
    run("xdotool", "keydown", "ctrl", "mousemove", *at)
    time.sleep(0.7)
    if len(args) > 3:
        run("import", "-window", "root", args[3])
    run("xdotool", "click", "1", "keyup", "ctrl")
elif command == "key":
    run("xdotool", "key", {"escape": "Escape", "q": "ctrl+q"}[args[1]])
elif command == "ocr":
    emit(ocr(args[1], args[2]))
else:
    sys.exit("unknown command")
