import { readFileSync } from "node:fs";

const SYSTEM_VERSION_PLIST = "/System/Library/CoreServices/SystemVersion.plist";

/** The Privacy & Security page that governs desktop control on this macOS.
 *  Self-contained so both Node and JXA can execute it. */
export function macosControlPermissionPage(major, minor) {
  if (!Number.isInteger(major) || major < 27) return "Accessibility";
  if (major === 27 && (!Number.isInteger(minor) || minor < 3)) {
    return "Device Control and Data Access";
  }
  return "System & App Protection Override";
}

/** Parses major and minor components from a macOS ProductVersion string. */
export function parseMacosProductVersion(version) {
  const match = /^(\d+)(?:\.(\d+))?(?:\.\d+)?$/.exec(String(version ?? "").trim());
  if (!match) return null;
  return {
    major: Number(match[1]),
    minor: match[2] === undefined ? 0 : Number(match[2]),
  };
}

/** Reads the running macOS's desktop-control Settings page name in Node. */
export function readMacosControlPermissionPage({
  readFile = readFileSync,
  platform = process.platform,
} = {}) {
  if (platform !== "darwin") return "Accessibility";
  try {
    const xml = readFile(SYSTEM_VERSION_PLIST, "utf8");
    const match = /<key>ProductVersion<\/key>\s*<string>([^<]+)<\/string>/.exec(xml);
    const parsed = parseMacosProductVersion(match?.[1]);
    return parsed ? macosControlPermissionPage(parsed.major, parsed.minor) : "Accessibility";
  } catch {
    return "Accessibility";
  }
}

/** Error message when Dure is trusted overall, but macOS refuses control of
 *  the target app (-25211) — e.g. Chosen Apps / Ask First on macOS 27.3+. */
function formatAppControlDenied(page) {
  return (
    "macOS does not let Dure control this app yet (-25211). " +
    "Answer macOS's permission prompt if one is open; otherwise add this app in " +
    "System Settings > Privacy & Security > " + page + "."
  );
}

/** Error message when macOS needs the person to answer an Automation prompt
 *  for System Events (-1744) instead of hanging until timeout. */
function formatAutomationPromptOpen() {
  return (
    "macOS is asking whether Dure may control System Events (Automation). " +
    "Answer macOS's prompt, then retry — or allow Dure in " +
    "System Settings > Privacy & Security > Automation."
  );
}

/** Error message when Automation permission for System Events was denied (-1743). */
export function formatAutomationDenied(cause) {
  var prefix = cause ? cause + "\n" : "";
  return (
    prefix +
    "(Automation permission is required: System Settings > Privacy & Security > Automation)"
  );
}

/** Error message when the overall desktop-control permission is not granted. */
export function formatControlPermissionRequired(page, purpose, cause) {
  var detail = purpose
    ? page + " permission is required " + purpose + " (System Settings > Privacy & Security > " + page + ")."
    : "(" + page + " permission is required: System Settings > Privacy & Security > " + page + ")";
  return cause ? cause + "\n" + detail : detail;
}

/** Error message when an osascript command times out while macOS may be waiting
 *  for a consent dialog. Input commands preserve the non-retry safety warning. */
export function formatPermissionPromptTimeout({ inputMayHaveBeenSent = false } = {}) {
  if (inputMayHaveBeenSent) {
    return (
      "computer_permission_prompt_open: macOS did not answer in time — a permission prompt may be open. " +
      "Input status is unknown; answer macOS's prompt if one is shown and inspect the app before retrying."
    );
  }
  return (
    "computer_permission_prompt_open: macOS did not answer in time — a permission prompt may be open. " +
    "Answer macOS's prompt if one is shown, then retry."
  );
}

/** JXA helper: reads the running macOS's desktop-control Settings page name
 *  from NSProcessInfo.operatingSystemVersion. */
function jxaMacosControlPermissionPage() {
  var info = $.NSProcessInfo && $.NSProcessInfo.processInfo;
  var version = info && info.operatingSystemVersion;
  if (!version || version.majorVersion === undefined) return "Accessibility";
  return macosControlPermissionPage(Number(version.majorVersion), Number(version.minorVersion));
}

/** JXA helper: extracts the numeric AppleEvent error code from a caught JXA
 *  error (`error.errorNumber` on real macOS, or `(-NNNN)` in error text). */
function jxaAppleEventErrorCode(error) {
  if (error && typeof error.errorNumber === "number" && Number.isFinite(error.errorNumber)) {
    return error.errorNumber;
  }
  var match = /\((-?\d+)\)/.exec(String(error && error.message || error));
  return match ? Number(match[1]) : null;
}

/** JXA helper: formats a caught AppleEvent error message with its errorNumber. */
function jxaErrorDetail(error) {
  var detail = String(error && error.message || error);
  var code = error && typeof error.errorNumber === "number" ? error.errorNumber : null;
  if (code !== null && detail.indexOf("(" + code + ")") < 0) {
    return detail + " (" + code + ")";
  }
  return detail;
}

/** JXA helper: constructs a permission error with its structured code. */
function jxaPermissionError(message, promptOpen, actionNotExecuted) {
  var error = new Error(message);
  // Not a refusal: computer_permission_denied
  error.code = promptOpen ? "computer_permission_prompt_open" : "computer_permission_denied";
  if (actionNotExecuted) error.actionNotExecuted = true;
  return error;
}

/** JXA helper: checks Automation permission for System Events without blocking
 *  on a TCC prompt. Throws `computer_permission_denied` (-1743) or
 *  `computer_permission_prompt_open` (-1744) immediately. */
function jxaCheckSystemEventsAutomation() {
  ObjC.import("AppKit");
  ObjC.import("CoreServices");
  // AEDataModel.h: AECreateDesc and AEDisposeDesc return OSErr (SInt16);
  // AppleEvents.h: AEDeterminePermissionToAutomateTarget returns OSStatus (SInt32).
  ObjC.bindFunction("AECreateDesc", ["short", ["unsigned int", "void *", "long", "void *"]]);
  ObjC.bindFunction("AEDisposeDesc", ["short", ["void *"]]);
  ObjC.bindFunction("AEDeterminePermissionToAutomateTarget", ["int", ["void *", "unsigned int", "unsigned int", "bool"]]);
  if (typeof $.AEDeterminePermissionToAutomateTarget !== "function" || typeof $.AECreateDesc !== "function") return;
  function probe() {
    var target = $("com.apple.systemevents").dataUsingEncoding($.NSUTF8StringEncoding);
    var desc = $.NSMutableData.dataWithLength(16);
    // typeApplicationBundleID = 'bund', typeWildCard = '****'
    var created = $.AECreateDesc(0x62756e64, target.bytes, Number(target.length), desc.mutableBytes);
    if (created !== 0) return created;
    var status = $.AEDeterminePermissionToAutomateTarget(desc.mutableBytes, 0x2a2a2a2a, 0x2a2a2a2a, false);
    if (typeof $.AEDisposeDesc === "function") $.AEDisposeDesc(desc.mutableBytes);
    return status;
  }
  var status = probe();
  // -600 (procNotFound): System Events is not running yet. Launch it silently
  // without activation or AppleEvents so TCC can report the true Automation
  // status instead of blocking on a dialog during the command.
  if (status === -600 && $.NSWorkspace && $.NSWorkspace.sharedWorkspace &&
      typeof $.NSWorkspace.sharedWorkspace.URLForApplicationWithBundleIdentifier === "function" &&
      typeof $.NSWorkspace.sharedWorkspace.launchApplicationAtURLOptionsConfigurationError === "function") {
    var url = $.NSWorkspace.sharedWorkspace.URLForApplicationWithBundleIdentifier($("com.apple.systemevents"));
    if (url && !url.isNil()) {
      // NSWorkspaceLaunchWithoutActivation (0x200) | NSWorkspaceLaunchAsync (0x10000)
      $.NSWorkspace.sharedWorkspace.launchApplicationAtURLOptionsConfigurationError(url, 0x00010200, $({}), null);
      for (var attempt = 0; attempt < 20 && status === -600; attempt++) {
        $.NSRunLoop.currentRunLoop.runUntilDate($.NSDate.dateWithTimeIntervalSinceNow(0.05));
        status = probe();
      }
    }
  }
  if (status === -1743) {
    throw jxaPermissionError(formatAutomationDenied("Not authorized to send Apple events to System Events. (-1743)"), false);
  }
  if (status === -1744) {
    throw jxaPermissionError(formatAutomationPromptOpen(), true);
  }
}

/** Serialized JXA permission helpers injected into desktop/input scripts. */
export function jxaPermissionHelpersSource() {
  return [
    macosControlPermissionPage.toString(),
    formatAppControlDenied.toString(),
    formatAutomationPromptOpen.toString(),
    formatAutomationDenied.toString(),
    formatControlPermissionRequired.toString(),
    jxaMacosControlPermissionPage.toString(),
    jxaAppleEventErrorCode.toString(),
    jxaErrorDetail.toString(),
    jxaPermissionError.toString(),
    jxaCheckSystemEventsAutomation.toString(),
  ].join("\n");
}
