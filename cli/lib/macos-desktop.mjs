// What `dure computer` reads of the macOS desktop: the displays, and where the
// windows of one app are.

import { jxaPermissionHelpersSource } from "./macos-computer-permissions.mjs";

// The window level of the Dock. Normal, floating and panel windows are below
// it; the menu bar, its items and open menus above.
const DOCK_LEVEL = 20;

// Runs in osascript's JavaScript (JXA), not in Node, so it must stay
// self-contained. All bounds are in the desktop's global coordinates.
function readDesktopFacts(request) {
  ObjC.import("AppKit");
  ObjC.import("CoreGraphics");
  ObjC.bindFunction("CGGetActiveDisplayList", ["int", ["unsigned int", "void *", "void *"]]);
  ObjC.bindFunction("CGWindowListCopyWindowInfo", ["id", ["unsigned int", "unsigned int"]]);
  var MAX_DISPLAYS = 32;
  // `screencapture -D` numbers the displays by this list, the main one first.
  function displays() {
    var ids = $.NSMutableData.dataWithLength(4 * MAX_DISPLAYS);
    var count = Ref("unsigned int");
    if ($.CGGetActiveDisplayList(MAX_DISPLAYS, ids.mutableBytes, count) !== 0) {
      throw new Error("The displays could not be read.");
    }
    var list = [];
    for (var index = 0; index < count[0]; index++) {
      var id = Ref("unsigned int");
      ids.getBytesRange(id, $.NSMakeRange(index * 4, 4));
      var bounds = $.CGDisplayBounds(id[0]);
      list.push({ x: bounds.origin.x, y: bounds.origin.y, width: bounds.size.width, height: bounds.size.height });
    }
    return list;
  }
  // The windows of these processes that a display shows now, front to back.
  // Needs no permission, and leaves out minimized and hidden windows and
  // those in another Space.
  function windowsOnScreen(pids) {
    var ON_SCREEN_ONLY = 1;
    var WITHOUT_DESKTOP = 16;
    return (ObjC.deepUnwrap($.CGWindowListCopyWindowInfo(ON_SCREEN_ONLY | WITHOUT_DESKTOP, 0)) || []).filter(function (entry) {
      return pids.indexOf(entry.kCGWindowOwnerPID) >= 0 && entry.kCGWindowAlpha > 0;
    }).map(function (entry) {
      var bounds = entry.kCGWindowBounds;
      return { id: entry.kCGWindowNumber, level: entry.kCGWindowLayer, x: bounds.X, y: bounds.Y, width: bounds.Width, height: bounds.Height };
    });
  }
  // All windows of these processes with their titles, shown now or not, each
  // process's front to back. Needs Accessibility / System & App Protection Override.
  function titledWindows(processes, pids) {
    var list = [];
    try {
      pids.forEach(function (pid) {
        var windows = processes.whose({ unixId: pid })[0].windows;
        // By index: the windows of windows() are found by title, so of two with
        // one title it answers the first twice.
        for (var index = 0, count = windows.length; index < count; index++) {
          var entry = windows[index].properties();
          list.push({ title: entry.name || "", x: entry.position[0], y: entry.position[1], width: entry.size[0], height: entry.size[1] });
        }
      });
    } catch (error) {
      var detail = jxaErrorDetail(error);
      var code = jxaAppleEventErrorCode(error);
      if (code === -25211 || /assistive access/i.test(detail)) {
        ObjC.import("ApplicationServices");
        var page = jxaMacosControlPermissionPage();
        if ($.AXIsProcessTrusted()) {
          throw new Error("computer_permission_denied: " + formatAppControlDenied(page));
        }
        throw new Error("computer_permission_denied: " + formatControlPermissionRequired(page, "", detail));
      }
      throw error;
    }
    return list;
  }

  var facts = { displays: displays() };
  if (request.sub === "screenshot" && request.app === undefined) return facts;
  var needsSystemEvents = request.sub === "state" || request.pid === undefined;
  if (!needsSystemEvents) {
    facts.pids = [request.pid];
    facts.onScreen = windowsOnScreen(facts.pids);
    return facts;
  }
  try {
    jxaCheckSystemEventsAutomation();
    var processes = Application("System Events").applicationProcesses;
    var front = request.sub === "state" ? processes.whose({ frontmost: true })[0] : undefined;
    facts.pids = request.pid !== undefined ? [request.pid]
      : request.app === undefined ? [front.unixId()] : processes.whose({ name: request.app }).unixId();
    facts.onScreen = windowsOnScreen(facts.pids);
    if (front) {
      facts.frontmost = front.name();
      facts.windows = titledWindows(processes, facts.pids);
    }
  } catch (error) {
    if (error && (error.code === "computer_permission_denied" || error.code === "computer_permission_prompt_open")) {
      throw new Error(error.code + ": " + (error.message || error));
    }
    if (jxaAppleEventErrorCode(error) === -1743) {
      throw new Error("computer_permission_denied: " + formatAutomationDenied(jxaErrorDetail(error)));
    }
    throw error;
  }
  return facts;
}

function readVisibleApps() {
  try {
    jxaCheckSystemEventsAutomation();
    return Application("System Events").applicationProcesses.whose({ backgroundOnly: false }).name();
  } catch (error) {
    if (error && (error.code === "computer_permission_denied" || error.code === "computer_permission_prompt_open")) {
      throw new Error(error.code + ": " + (error.message || error));
    }
    if (jxaAppleEventErrorCode(error) === -1743) {
      throw new Error("computer_permission_denied: " + formatAutomationDenied(jxaErrorDetail(error)));
    }
    throw error;
  }
}

/** Visible running apps (`dure computer apps`), using the non-blocking
 *  System Events Automation check so an open prompt never hangs until timeout. */
export function visibleApps(osa) {
  const names = JSON.parse(osa(
    `${jxaPermissionHelpersSource()}\n${readVisibleApps.toString()}\nJSON.stringify(readVisibleApps());`,
    ["-l", "JavaScript"],
  ));
  return names.join("\n");
}

/** The desktop as `request` (the parsed state or capture command) needs
 * it, read in one go. `osa` runs an osascript script and answers its output. */
function readDesktop({ sub, app, pid }, osa) {
  const facts = JSON.parse(osa(
    `${jxaPermissionHelpersSource()}\n${readDesktopFacts.toString()}\nJSON.stringify(readDesktopFacts(${JSON.stringify({ sub, app, pid })}));`,
    ["-l", "JavaScript"],
  ));
  if (facts.pids?.length === 0) {
    throw new Error(`computer_app_not_running: No running app is named ${app}. dure computer apps lists them.`);
  }
  return facts;
}

/** The number of the display that shows most of `window`, undefined where none does. */
function displayNumber(window, displays) {
  const overlap = (start, length, otherStart, otherLength) =>
    Math.max(0, Math.min(start + length, otherStart + otherLength) - Math.max(start, otherStart));
  const shown = displays.map((display) =>
    overlap(window.x, window.width, display.x, display.width) * overlap(window.y, window.height, display.y, display.height));
  const most = Math.max(0, ...shown);
  return most > 0 ? shown.indexOf(most) + 1 : undefined;
}

/** Whether two readings of one window's bounds agree, up to rounding. */
function sameBounds(one, other) {
  return ["x", "y", "width", "height"].every((key) => Math.abs(one[key] - other[key]) <= 1);
}

/** What `dure computer state` prints: the frontmost app, the app's window
 * titles, then each display by its number with the app's windows on it. */
export function desktopState(request, osa) {
  const { displays, frontmost, windows, onScreen } = readDesktop(request, osa);
  const titles = new Map();
  for (const window of windows) {
    // A window that isn't shown keeps its last position, so only one that is
    // found on screen has a display.
    const shown = onScreen.findIndex((candidate) => sameBounds(candidate, window));
    const number = shown < 0 ? undefined : displayNumber(onScreen.splice(shown, 1)[0], displays);
    titles.set(number, [...(titles.get(number) ?? []), JSON.stringify(window.title)]);
  }
  const line = (label, number) => (titles.has(number) ? `${label}: ${titles.get(number).join(", ")}` : label);
  return [
    `frontmost: ${frontmost}`,
    ...(windows.length > 0 ? [`windows(${request.app ?? frontmost}): ${windows.map(({ title }) => title).join(", ")}`] : []),
    ...displays.map(({ width, height }, index) =>
      line(`display ${index + 1} (${index === 0 ? "main, " : ""}${width}x${height})`, index + 1)),
    ...(titles.has(undefined) ? [line("on no display", undefined)] : []),
  ].join("\n");
}

/** Only a display capture may omit the selector. Never widen a failed window
 * lookup to the whole screen, which could expose another app's contents. */
export function captureOptions(request, osa) {
  const single = request.sub === "window";
  if (!single && request.display === undefined && request.app === undefined) return [];
  const { displays, onScreen, pids } = readDesktop(request, osa);
  if (!single && request.app === undefined) {
    if (request.display <= displays.length) return ["-D", String(request.display)];
    throw new Error(`computer_display_not_found: There is no display ${request.display}. This Mac has ${displays.length}; dure computer state lists them.`);
  }
  if (single && pids.length !== 1) {
    throw new Error(`computer_app_ambiguous: Several running apps match. Select one with --pid: ${pids.join(", ")}.`);
  }
  // An app's menu bar item is on every display, so it says nothing about where
  // the app is.
  const front = onScreen.find((window) => window.level < DOCK_LEVEL && displayNumber(window, displays));
  if (!front) {
    throw new Error(`computer_window_not_on_display: No display shows a window of ${request.app ?? "PID " + request.pid}. Check dure computer state for minimized or hidden windows and other Spaces.`);
  }
  if (!single) return ["-D", String(displayNumber(front, displays))];
  if (!Number.isSafeInteger(front.id) || front.id <= 0 || front.id > 0xffffffff) {
    throw new Error("computer_window_not_on_display: The window has no capture ID. Check the app's windows and retry.");
  }
  // Exclude attached windows (-a) and the shadow (-o).
  return ["-a", "-o", "-l", String(front.id)];
}

// Runs inside the same osascript process as the target identity checks. Keep
// native references local. Only the bounded descriptions cross back to Node.
export function macAccessibility(pid) {
  ObjC.import("ApplicationServices");
  var controlPage = jxaMacosControlPermissionPage();
  function appControlDenied(actionNotExecuted) {
    return jxaPermissionError(formatAppControlDenied(controlPage), false, actionNotExecuted);
  }
  if (!$.AXIsProcessTrusted()) {
    throw jxaPermissionError(formatControlPermissionRequired(controlPage, "to inspect controls"), false);
  }
  // Bind CF types as objects so JXA can read the arrays and preserve AX handles.
  ObjC.bindFunction("AXUIElementCreateApplication", ["id", ["int"]]);
  ObjC.bindFunction("AXUIElementCopyAttributeValue", ["int", ["id", "id", "id *"]]);
  ObjC.bindFunction("AXUIElementCopyAttributeValues", ["int", ["id", "id", "long", "long", "id *"]]);
  ObjC.bindFunction("AXUIElementCopyMultipleAttributeValues", ["int", ["id", "id", "unsigned int", "id *"]]);
  ObjC.bindFunction("CFHash", ["unsigned long", ["id"]]);
  var app = $.AXUIElementCreateApplication(pid);
  var limit = 256;
  var attributes = $(["AXRole", "AXTitle", "AXDescription", "AXEnabled", "AXSubrole", "AXProtectedContent", "AXPlaceholderValue"]);
  function scalar(value) {
    var raw = ObjC.unwrap(value);
    return ["string", "boolean", "number"].indexOf(typeof raw) >= 0 ? raw : null;
  }
  function get(element, name) {
    var result = Ref();
    var error = $.AXUIElementCopyAttributeValue(element, $(name), result);
    if (error === -25211) throw appControlDenied();
    return error === 0 ? scalar(result[0]) : null;
  }
  function verifyAccess() {
    var result = Ref();
    var error = $.AXUIElementCopyAttributeValue(app, $("AXRole"), result);
    if (error === -25211) throw appControlDenied();
  }
  function list(element, name, count) {
    var result = Ref();
    var error = $.AXUIElementCopyAttributeValues(element, $(name), 0, count, result);
    if (error === -25211) throw appControlDenied();
    // An empty collection can return illegalArgument for start index zero.
    if (error === -25201 || error === -25205 || error === -25212) return [];
    if (error !== 0) return null;
    var items = [];
    for (var i = 0; i < Math.min(count, Number(result[0].count)); i++) items.push(result[0].objectAtIndex(i));
    return items;
  }
  function describe(element, path) {
    var result = Ref();
    var error = $.AXUIElementCopyMultipleAttributeValues(element, attributes, 0, result);
    if (error === -25211) throw appControlDenied();
    if (error !== 0) return null;
    function field(index) { return scalar(result[0].objectAtIndex(index)); }
    var role = field(0);
    if (!role) return null;
    var secure = role === "AXSecureTextField" || field(4) === "AXSecureTextField" || field(5);
    var title = field(1);
    var label = field(2) || field(6);
    function clip(value) {
      return typeof value === "string" && value.length > 160 ? value.slice(0, 159) + "…" : value;
    }
    // A path alone can silently select a replacement control after a redraw.
    var id = path + "-" + Number($.CFHash(element)).toString(16);
    var info = { id: id, role: clip(role), title: clip(title), label: clip(label),
      value: secure ? null : clip(get(element, "AXValue")), enabled: field(3) };
    if (title !== info.title || label !== info.label) info.clipped = true;
    return info;
  }
  function walk() {
    var start = Date.now();
    var windows = list(app, "AXWindows", 1);
    if (!windows || !windows.length) return null;
    var queue = [{ element: windows[0], path: "@0", depth: 0 }];
    var rows = [];
    var truncated = false;
    for (var i = 0; i < queue.length; i++) {
      if (Date.now() - start >= 3000) { truncated = true; break; }
      var entry = queue[i];
      var info = describe(entry.element, entry.path);
      if (!info) { truncated = true; continue; }
      rows.push({ element: entry.element, info: info });
      // Read at most one child past the remaining budget to detect truncation.
      var room = entry.depth < 24 ? limit - queue.length : 0;
      var children = list(entry.element, "AXChildren", room + 1);
      if (!children || children.length > room) truncated = true;
      for (var j = 0; children && j < Math.min(children.length, room); j++) {
        queue.push({ element: children[j], path: entry.path + "." + j, depth: entry.depth + 1 });
      }
    }
    return rows.length ? { rows: rows, truncated: truncated } : null;
  }
  function select(selector) {
    var byId = /^@0(?:\.\d+)*-[\da-f]+$/.test(selector);
    var tree = walk();
    if (!tree || (!byId && tree.truncated)) return null;
    var matches = tree.rows.filter(function (row) {
      var info = row.info;
      if (byId) return info.id === selector;
      return !info.clipped && (info.title === selector || info.label === selector);
    });
    return matches.length === 1 ? matches[0] : null;
  }
  function pressState(row) {
    return JSON.stringify([row.info, get(row.element, "AXExpanded"), get(row.element, "AXSelected")]);
  }
  function position(element) {
    ObjC.bindFunction("AXValueGetValue", ["bool", ["id", "int", "void *"]]);
    function attribute(object, name) {
      var ref = Ref();
      return $.AXUIElementCopyAttributeValue(object, $(name), ref) === 0 ? ref[0] : null;
    }
    function pair(value, type) {
      var bytes = $.NSMutableData.dataWithLength(16);
      if (!value || !$.AXValueGetValue(value, type, bytes.mutableBytes)) return null;
      var first = Ref("double"), second = Ref("double");
      bytes.getBytesRange(first, $.NSMakeRange(0, 8));
      bytes.getBytesRange(second, $.NSMakeRange(8, 8));
      return [first[0], second[0]];
    }
    var control = element || attribute(app, "AXFocusedUIElement");
    if (!control) return null;
    var point = pair(attribute(control, "AXPosition"), 1); // CGPoint
    var size = pair(attribute(control, "AXSize"), 2); // CGSize
    if (!point || !size || size[0] <= 0 || size[1] <= 0) return null;
    return { x: point[0] + size[0] / 2, y: point[1] + size[1] / 2 };
  }
  return { app: app, get: get, verifyAccess: verifyAccess, appControlDenied: appControlDenied, walk: walk, select: select, pressState: pressState, position: position };
}

export function describeTree({ elements, truncated, full }, target) {
  return [
    ...(full ? [`Turned on full accessibility for ${target}. It stays on until the app quits.`] : []),
    ...elements.map((element) => JSON.stringify(element)),
    ...(truncated ? ["Tree truncated. Some controls may be missing."] : []),
  ].join("\n");
}
