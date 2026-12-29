import { spawnSync } from "./program-launch.mjs";
import { isDureAppBundle, performComputerInput } from "./computer-input.mjs";
import {
  formatPermissionPromptTimeout,
  jxaPermissionHelpersSource,
} from "./macos-computer-permissions.mjs";
import { macAccessibility } from "./macos-desktop.mjs";
import { showMacPointer } from "./macos-computer-pointer.mjs";

// This adapter runs in JXA, not Node. No target is launched or resolved again by
// name after selection. NSRunningApplication.launchDate can be nil, so use the
// same kernel process unique ID as scripts/native/owned-process-observer.c.
export function createMacComputerDesktop(lockRoot) {
  ObjC.import("AppKit");
  ObjC.import("ApplicationServices");
  ObjC.import("Carbon");
  ObjC.bindFunction("proc_pidinfo", ["int", ["int", "int", "uint64_t", "void *", "int"]]);
  // NSData.bytes is void*. Bind explicitly to avoid JXA's incompatible Ref
  // conversion for the framework's const UniChar* declaration.
  ObjC.bindFunction("CGEventKeyboardSetUnicodeString", ["void", ["void *", "unsigned long", "void *"]]);
  ObjC.bindFunction("CGPreflightPostEventAccess", ["bool", []]);
  ObjC.bindFunction("CGEventPostToPid", ["void", ["int", "void *"]]);
  ObjC.bindFunction("CGEventSourceSecondsSinceLastEventType", ["double", ["int", "unsigned int"]]);
  ObjC.bindFunction("CFDataGetBytePtr", ["void *", ["void *"]]);
  ObjC.bindFunction("UCKeyTranslate", ["int", ["void *", "unsigned short", "unsigned short", "unsigned int", "unsigned int", "unsigned int", "void *", "unsigned long", "void *", "void *"]]);
  // The app macOS holds responsible for a process: the one that started it,
  // also for a helper launchd started for it, such as a WebContent process.
  ObjC.bindFunction("responsibility_get_pid_responsible_for_pid", ["int", ["int"]]);
  var events = Application("System Events");
  // Modifier keys as a person presses them: the left key's code, the flags it
  // sets (generic and left-device bits) and its Carbon state for UCKeyTranslate.
  var MODIFIER_KEYS = {
    "command down": { code: 55, flags: 0x100008 },
    "shift down": { code: 56, flags: 0x20002, carbon: 2 },
    "option down": { code: 58, flags: 0x80020, carbon: 8 },
    "control down": { code: 59, flags: 0x40001 },
  };
  // Layout levels searched in order for a character. type uses only the first
  // two: Option can act as Meta in terminals, so Option characters stay text.
  var LAYOUT_LEVELS = [[], ["shift down"], ["option down"], ["shift down", "option down"]];
  var TEXT_LEVEL_COUNT = 2;
  // A person types digits and symbols on the main keys; keypad keys can mean
  // something else (application keypad mode), so they never produce characters.
  var KEYPAD_CODES = [65, 67, 69, 71, 75, 76, 78, 81, 82, 83, 84, 85, 86, 87, 88, 89, 91, 92, 95];
  var DELIVERY_SETTLE_MS = 50;
  function createLayoutKeys() {
    // Resolve against the current ASCII-capable layout, including punctuation
    // modifiers. Do not assume ANSI/US key positions or switch the user's IME.
    var source = $.TISCopyCurrentASCIICapableKeyboardLayoutInputSource();
    var layout = $.TISGetInputSourceProperty(source, $.kTISPropertyUnicodeKeyLayoutData);
    var data = $.CFDataGetBytePtr(layout);
    var keys = Object.create(null);
    var scannedLevels = 0;
    function scan(level) {
      var modifiers = LAYOUT_LEVELS[level];
      var state = modifiers.reduce(function (bits, name) { return bits | MODIFIER_KEYS[name].carbon; }, 0);
      for (var code = 0; code < 128; code++) {
        if (KEYPAD_CODES.indexOf(code) >= 0) continue;
        var dead = $.NSMutableData.dataWithLength(4);
        var length = $.NSMutableData.dataWithLength(8);
        var output = $.NSMutableData.dataWithLength(8);
        var status = $.UCKeyTranslate(data, code, 0, state, $.LMGetKbdType(), 1, dead.mutableBytes, 4, length.mutableBytes, output.mutableBytes);
        var text = ObjC.unwrap($.NSString.alloc.initWithDataEncoding(output, $.NSUTF16LittleEndianStringEncoding));
        text = status === 0 && text ? text.replace(/\u0000+$/, "") : "";
        // Printable characters, plus Tab and Return; a line feed is typed with Return.
        if (!text || /[\u0000-\u0008\u000a-\u000c\u000e-\u001f\u007f]/.test(text)) continue;
        var key = { code: code, level: level, modifiers: modifiers };
        if (!(text in keys)) keys[text] = key;
        if (text === "\r" && !("\n" in keys)) keys["\n"] = key;
      }
    }
    return function (character, levelCount) {
      while (!(character in keys) && scannedLevels < levelCount) scan(scannedLevels++);
      var key = keys[character];
      return key && key.level < levelCount ? key : null;
    };
  }
  function keyEvent(source, code, down, flags, text) {
    var event = $.CGEventCreateKeyboardEvent(source, code, down);
    $.CGEventSetFlags(event, flags);
    if (text !== undefined) {
      var bytes = $(text).dataUsingEncoding($.NSUTF16LittleEndianStringEncoding);
      $.CGEventKeyboardSetUnicodeString(event, text.length, bytes.bytes);
    }
    return event;
  }
  // One keystroke as a keyboard produces it: each modifier key goes down, then
  // the key, then the modifiers come up in reverse. Apps that read physical
  // keys (web VNC and remote-desktop canvases) need the modifier presses, not
  // only flags. All events are built first so nothing interrupts a held key.
  function postKeystroke(target, keystroke, checkTarget) {
    var source = $.CGEventSourceCreate(-1); // Private state: do not inherit held modifiers.
    var flags = 0;
    var sequence = [];
    keystroke.modifiers.forEach(function (name) {
      flags |= MODIFIER_KEYS[name].flags;
      sequence.push(keyEvent(source, MODIFIER_KEYS[name].code, true, flags));
    });
    sequence.push(keyEvent(source, keystroke.code, true, flags, keystroke.text));
    sequence.push(keyEvent(source, keystroke.code, false, flags, keystroke.text));
    keystroke.modifiers.slice().reverse().forEach(function (name) {
      flags &= ~MODIFIER_KEYS[name].flags;
      sequence.push(keyEvent(source, MODIFIER_KEYS[name].code, false, flags));
    });
    checkTarget();
    sequence.forEach(function (event) { $.CGEventPostToPid(target.pid, event); });
    // Posting is buffered: events still queued when this process exits are
    // lost. A synchronous HID state query flushes them to the window server.
    $.CGEventSourceFlagsState(1); // kCGEventSourceStateHIDSystemState
  }
  // System Events keystroke can remap non-Latin text through the current
  // keyboard layout. Attach each exact Unicode scalar, and press the layout's
  // key for it when one exists without Option; other characters go as text on
  // key code 0. Do not use or replace the user's clipboard.
  function textKeystrokes(text, layoutKey) {
    return Array.from(text).map(function (character) {
      var key = layoutKey(character, TEXT_LEVEL_COUNT) || { code: 0, modifiers: [] };
      return { code: key.code, modifiers: key.modifiers, text: character };
    });
  }
  function chordKeystroke(action, layoutKey) {
    var key = action.code !== undefined ? { code: action.code, modifiers: [] } : layoutKey(action.character, LAYOUT_LEVELS.length);
    if (!key) throw new Error("The key is unavailable in the current keyboard layout. Use type for Unicode text.");
    return { code: key.code, modifiers: action.modifiers.concat(key.modifiers.filter(function (name) {
      return action.modifiers.indexOf(name) < 0;
    })) };
  }
  function wait(milliseconds) {
    $.NSRunLoop.currentRunLoop.runUntilDate($.NSDate.dateWithTimeIntervalSinceNow(milliseconds / 1000));
  }
  function withPointer(request, target, work) {
    var hide;
    function mark(ax, element) {
      if (!request.pointer) return;
      try {
        var point = (ax || macAccessibility(target.pid)).position(element);
        if (point && Number.isFinite(point.x) && Number.isFinite(point.y)) hide = showMacPointer(point, request.pointer);
      } catch {
        // A missing position or unavailable panel must not change input.
      }
    }
    try {
      return work(mark);
    } finally {
      if (hide) {
        wait(350);
        hide();
      }
    }
  }
  function actOnControl(request, target, checkTarget, mark) {
    var ax = macAccessibility(target.pid);
    var fill = request.sub === "fill";
    var row = ax.select(request.element);
    if (!row) { wait(80); row = ax.select(request.element); }
    function refuse(message) {
      var error = new Error(message);
      error.code = "computer_target_refused";
      throw error;
    }
    if (!row) refuse("No unique control matched. Run tree and choose a current ID.");
    var element = row.element;
    if (row.info.enabled === false) refuse("That control is disabled. Check tree for an enabled one.");
    ObjC.bindFunction("AXUIElementGetPid", ["int", ["id", "int *"]]);
    var owner = Ref();
    var ownerError = $.AXUIElementGetPid(element, owner);
    if (ownerError === -25211) throw ax.appControlDenied();
    if (ownerError !== 0 || Number(owner[0]) !== target.pid) {
      refuse("That control is outside the selected app. Check tree for an app-owned control.");
    }
    var before;
    if (fill) {
      ObjC.bindFunction("AXUIElementIsAttributeSettable", ["int", ["id", "id", "bool *"]]);
      ObjC.bindFunction("AXUIElementSetAttributeValue", ["int", ["id", "id", "id"]]);
      var writable = Ref();
      var settableError = $.AXUIElementIsAttributeSettable(element, $("AXValue"), writable);
      if (settableError === -25211) throw ax.appControlDenied();
      if (["AXTextField", "AXTextArea", "AXComboBox", "AXSearchField"].indexOf(row.info.role) < 0 ||
          ax.get(element, "AXSubrole") === "AXSecureTextField" || ax.get(element, "AXProtectedContent") ||
          settableError !== 0 || !writable[0]) {
        refuse("That control is not an editable text field. Choose a writable, non-secure field from tree.");
      }
      if (ax.get(element, "AXValue") === request.text) return;
    } else {
      ObjC.bindFunction("AXUIElementCopyActionNames", ["int", ["id", "id *"]]);
      ObjC.bindFunction("AXUIElementPerformAction", ["int", ["id", "id"]]);
      var actions = Ref();
      var actionsError = $.AXUIElementCopyActionNames(element, actions);
      if (actionsError === -25211) throw ax.appControlDenied();
      if (actionsError !== 0 || !actions[0].containsObject($("AXPress"))) {
        refuse("That control does not support AXPress. Choose a pressable control from tree.");
      }
      before = ax.pressState(row);
    }
    // Re-resolve the selector after preparation, then act on the original
    // handle. Never let a moved row or a newly ambiguous label redirect input.
    function recheck() {
      var current = ax.select(request.element);
      if (!current || current.info.id !== row.info.id || current.info.enabled === false ||
          (fill && current.info.value !== row.info.value)) {
        refuse("The control changed. Check tree before choosing it again.");
      }
    }
    recheck();
    mark(ax, element);
    checkTarget(recheck);
    var status = fill
      ? $.AXUIElementSetAttributeValue(element, $("AXValue"), $(request.text))
      : $.AXUIElementPerformAction(element, $("AXPress"));
    if (status === -25211) throw ax.appControlDenied(true);
    // An AX reply can be lost even after the action ran. Repeat only reads.
    for (var attempt = 0; attempt < 3; attempt++) {
      wait([50, 150, 300][attempt]);
      if (fill) {
        if (ax.get(element, "AXValue") === request.text) return;
      } else {
        var after = ax.walk();
        if (!after) continue;
        var match = after.rows.find(function (item) { return item.info.id === row.info.id; });
        if (match ? ax.pressState(match) !== before : !after.truncated) return;
      }
    }
    throw new Error(status !== 0 ? "The app did not confirm the Accessibility action."
      : fill ? "The field did not retain the requested value." : "The control showed no change after the press.");
  }
  function snapshot(pid) {
    var app = $.NSRunningApplication.runningApplicationWithProcessIdentifier(pid);
    if (app.isNil() || app.terminated) return null;
    var bytes = $.NSMutableData.dataWithLength(56);
    if ($.proc_pidinfo(pid, 17, 0, bytes.mutableBytes, 56) !== 56) return null;
    var identity = ObjC.unwrap(bytes.subdataWithRange($.NSMakeRange(16, 8)).base64EncodedStringWithOptions(0));
    if (!identity || identity === "AAAAAAAAAAA=") return null;
    // p_idversion changes when the process runs another program.
    var version = ObjC.unwrap(bytes.subdataWithRange($.NSMakeRange(32, 4)).base64EncodedStringWithOptions(0));
    if (!version) return null;
    function bundleOf(running) {
      var id = running && !running.isNil() ? ObjC.unwrap(running.bundleIdentifier) : undefined;
      return typeof id === "string" ? id : "";
    }
    var ownerPid = Number($.responsibility_get_pid_responsible_for_pid(pid));
    return {
      pid: Number(pid),
      generation: identity + ":" + version,
      bundle: bundleOf(app),
      // Unknown where the lookup answers nothing: then no input is sent.
      ownerBundle: ownerPid > 0 ? bundleOf($.NSRunningApplication.runningApplicationWithProcessIdentifier(ownerPid)) : null,
      // NSApplicationActivationPolicyRegular is 0: an app of its own.
      policy: Number(app.activationPolicy),
    };
  }
  return {
    // Lock the directory itself, not a marker that might survive a crash.
    // Darwin releases flock when osascript exits, including on timeout.
    reserve: function (pid) {
      ObjC.bindFunction("open", ["int", ["char *", "int"]]);
      ObjC.bindFunction("flock", ["int", ["int", "int"]]);
      ObjC.bindFunction("close", ["int", ["int"]]);
      var directory = lockRoot + "/" + pid;
      $.NSFileManager.defaultManager.createDirectoryAtPathWithIntermediateDirectoriesAttributesError($(directory), true, $({}), null);
      var fd = $.open(directory, 0x100000 | 0x100); // O_DIRECTORY | O_NOFOLLOW
      if (fd < 0) throw new Error("Could not coordinate desktop input. Check the Dure home directory.");
      var deadline = this.now() + 15000;
      while ($.flock(fd, 2 | 4) !== 0) { // LOCK_EX | LOCK_NB
        if (this.now() >= deadline) {
          $.close(fd);
          var error = new Error("Another agent is still using the app. Check its state before trying again.");
          error.code = "computer_target_refused";
          throw error;
        }
        wait(50);
      }
      return function () { $.close(fd); };
    },
    resolve: function (request) {
      if (request.pid === undefined) jxaCheckSystemEventsAutomation();
      var pids;
      try {
        pids = request.pid !== undefined
          ? [request.pid]
          : events.applicationProcesses.whose({ name: request.app }).unixId();
      } catch (error) {
        if (jxaAppleEventErrorCode(error) === -1743) {
          throw jxaPermissionError(formatAutomationDenied(jxaErrorDetail(error)), false);
        }
        throw error;
      }
      // Do not collapse an ambiguous name to one candidate just because one
      // process could not be inspected or exited during enumeration.
      if (request.pid !== undefined) {
        var selected = snapshot(request.pid);
        return selected ? [selected] : [];
      }
      return pids.map(function (pid) { return snapshot(pid) || { pid: Number(pid), generation: null }; });
    },
    observe: function (pid) {
      // NSRunningApplication/NSWorkspace observations refresh on the run loop.
      wait(1);
      var value = snapshot(pid);
      if (value) {
        value.frontmostPid = Number($.NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier);
        // HID key down/up ages only. Never observe the keys or text.
        if (value.frontmostPid === pid) value.keyboardIdleMs = 1000 * Math.min(
          $.CGEventSourceSecondsSinceLastEventType(1, 10), $.CGEventSourceSecondsSinceLastEventType(1, 11));
      }
      return value;
    },
    activate: function (target) {
      var current = snapshot(target.pid);
      if (!current || current.generation !== target.generation) return false;
      var app = $.NSRunningApplication.runningApplicationWithProcessIdentifier(target.pid);
      return !app.isNil() && !app.terminated && Boolean(app.activateWithOptions($.NSApplicationActivateIgnoringOtherApps));
    },
    now: function () { return Number($.NSProcessInfo.processInfo.systemUptime) * 1000; },
    wait: wait,
    tree: function (request, target, beforeWrite) {
      var ax = macAccessibility(target.pid);
      if (request.full && !ax.get(ax.app, "AXManualAccessibility")) {
        ObjC.bindFunction("AXUIElementSetAttributeValue", ["int", ["id", "id", "id"]]);
        beforeWrite();
        var status = $.AXUIElementSetAttributeValue(ax.app, $("AXManualAccessibility"), $(true));
        if (status === -25211) throw ax.appControlDenied(true);
        // Electron creates renderer accessibility objects asynchronously.
        wait(2200);
        if (status !== 0 && !ax.get(ax.app, "AXManualAccessibility")) {
          throw new Error("The app did not confirm full accessibility. Run tree without --full.");
        }
      }
      var tree = ax.walk();
      if (!tree) { wait(100); tree = ax.walk(); }
      if (!tree) throw new Error("The app exposed no accessible window. Check dure computer state.");
      return { elements: tree.rows.map(function (row) { return row.info; }), truncated: tree.truncated, full: request.full };
    },
    send: function (request, target, checkTarget) {
      if (request.sub === "menu") {
        try {
          var process = events.applicationProcesses.whose({ unixId: target.pid })[0];
          var item = process.menuBars[0].menuBarItems.byName(request.menu).menus[0].menuItems.byName(request.item);
          checkTarget();
          item.click();
        } catch (error) {
          var detail = jxaErrorDetail(error);
          var code = jxaAppleEventErrorCode(error);
          if (code === -1743) {
            throw jxaPermissionError(formatAutomationDenied(detail), false, true);
          }
          if (code === -25211 || /assistive access/i.test(detail)) {
            var page = jxaMacosControlPermissionPage();
            throw jxaPermissionError(
              $.AXIsProcessTrusted()
                ? formatAppControlDenied(page)
                : formatControlPermissionRequired(page, "to click menu items", detail),
              false,
              true,
            );
          }
          throw error;
        }
        return;
      }
      return withPointer(request, target, function (mark) {
        if (request.sub === "press" || request.sub === "fill") return actOnControl(request, target, checkTarget, mark);
        var controlPage = jxaMacosControlPermissionPage();
        if (!$.CGPreflightPostEventAccess() || !$.AXIsProcessTrusted()) {
          throw jxaPermissionError(formatControlPermissionRequired(controlPage, "to send input"), false);
        }
        var ax = macAccessibility(target.pid);
        ax.verifyAccess();
        var layoutKey = createLayoutKeys();
        var keystrokes = request.sub === "type"
          ? textKeystrokes(request.text, layoutKey)
          : [chordKeystroke(request.keyAction, layoutKey)];
        mark(ax);
        try {
          keystrokes.forEach(function (keystroke) { postKeystroke(target, keystroke, checkTarget); });
        } finally {
          // The window server drops events the target has not taken at exit.
          wait(DELIVERY_SETTLE_MS);
        }
      });
    },
  };
}

function computerInputScript(request) {
  return `var request = ${JSON.stringify(request)};\n` +
    `${jxaPermissionHelpersSource()}\n` +
    (request.pointer ? showMacPointer.toString() + "\n" : "") +
    (request.pointer || ["tree", "press", "fill", "type", "key"].includes(request.sub) ? macAccessibility.toString() + "\n" : "") +
    `${isDureAppBundle.toString()}\n${performComputerInput.toString()}\n${createMacComputerDesktop.toString()}\n` +
    `JSON.stringify(performComputerInput(request, createMacComputerDesktop(request.lockRoot)));`;
}

export function runMacComputerInput(request, { run = spawnSync, platform = process.platform } = {}) {
  if (platform !== "darwin") throw new Error("computer_unsupported_platform: Desktop input requires macOS.");
  const result = run("osascript", ["-l", "JavaScript", "-e", computerInputScript(request)], {
    encoding: "utf8", timeout: 45_000,
  });
  if (result.status !== 0) {
    if (result.error?.code === "ETIMEDOUT") {
      throw new Error(formatPermissionPromptTimeout({
        inputMayHaveBeenSent: request.sub !== "tree" || request.full === true,
      }));
    }
    const cause = result.error?.code || result.stderr?.trim() || "osascript failed";
    throw new Error(`computer_native_error: ${cause}. Input status is unknown; inspect the app before retrying.`);
  }
  let receipt;
  try { receipt = JSON.parse(result.stdout); } catch {
    throw new Error("computer_invalid_receipt: Input status is unknown; inspect the app before retrying.");
  }
  if (receipt?.ok !== true) {
    throw new Error(`${receipt?.error?.code ?? "computer_native_error"}: ${receipt?.error?.message ?? "Desktop input failed."}`);
  }
  const expectedFocusMode = request.sub === "activate" || request.foreground === true ? "foreground" : "background";
  if (!Number.isSafeInteger(receipt.pid) || receipt.pid <= 1 || receipt.action !== request.sub || receipt.focusMode !== expectedFocusMode ||
      (request.pid !== undefined && request.pid !== receipt.pid)) {
    throw new Error("computer_invalid_receipt: Input status is unknown; inspect the app before retrying.");
  }
  return receipt;
}
