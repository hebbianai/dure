// What `dure computer` reads of the macOS desktop: the displays, and where the
// windows of one app are.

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
  // process's front to back. Needs Accessibility.
  function titledWindows(processes, pids) {
    var list = [];
    pids.forEach(function (pid) {
      var windows = processes.whose({ unixId: pid })[0].windows;
      // By index: the windows of windows() are found by title, so of two with
      // one title it answers the first twice.
      for (var index = 0, count = windows.length; index < count; index++) {
        var entry = windows[index].properties();
        list.push({ title: entry.name || "", x: entry.position[0], y: entry.position[1], width: entry.size[0], height: entry.size[1] });
      }
    });
    return list;
  }

  var facts = { displays: displays() };
  if (request.sub === "screenshot" && request.app === undefined) return facts;
  var processes = Application("System Events").applicationProcesses;
  var front = request.sub === "state" ? processes.whose({ frontmost: true })[0] : undefined;
  facts.pids = request.pid !== undefined ? [request.pid]
    : request.app === undefined ? [front.unixId()] : processes.whose({ name: request.app }).unixId();
  facts.onScreen = windowsOnScreen(facts.pids);
  if (front) {
    facts.frontmost = front.name();
    facts.windows = titledWindows(processes, facts.pids);
  }
  return facts;
}

/** The desktop as `request` (the parsed state or capture command) needs
 * it, read in one go. `osa` runs an osascript script and answers its output. */
function readDesktop({ sub, app, pid }, osa) {
  const facts = JSON.parse(osa(
    `${readDesktopFacts.toString()}\nJSON.stringify(readDesktopFacts(${JSON.stringify({ sub, app, pid })}));`,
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
