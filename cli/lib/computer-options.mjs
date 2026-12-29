import { missingOptionValue } from "./option-value.mjs";
// Validate all desktop input before invoking an OS command. The shared CLI
// parser accepts unrelated flags and cannot distinguish options from payloads.
export const COMPUTER_HELP = `dure computer <sub> — macOS desktop control (osascript)
  apps                              List running apps
  state [--app A]                    Show the frontmost app, and the app's windows
                                     on each display
  activate --app A                   Bring an app to the front
  type --app A <text...>              Send text without activating the app
  type --app A --text "text"          Type an explicit text argument
  key --app A <return|cmd+s|…>         Send a key without activating the app
  key --app A --key cmd+s             Send an explicit key argument
  type --app A --foreground <text>    Activate the app, then type
  key --app A --foreground cmd+s      Activate the app, then send a key
  menu --app A <menu> <item>          Click a menu item
  window --app A [path]              Capture only A's front window, even if covered
  tree --app A                       List up to 256 controls in the first AX window
  tree --app A --full                Enable full accessibility until A quits, then list
  press --app A <id|label>           Press a control without activation
  fill --app A <id|label> <text>     Replace a field's value without typing
  screenshot [path]                  Capture the main display and return its path
  screenshot --display 2 [path]      Capture that display, as state numbers them
  screenshot --app A [path]          Capture the display with A's front window

An app may also be the first positional argument:
  type <app> <text...>
  key <app> <key>
  menu <app> <menu> <item>
Use a current tree ID or an exact unique title or label for press and fill.
Inspect the result before retrying an unconfirmed action. There is no
pointer, keystroke or foreground fallback for either command.
press, fill, type and key briefly show the agent's own click-through pointer
when the control has a position. Use --no-pointer or DURE_COMPUTER_POINTER=0
to hide it.
window, tree, press, fill, activate, type and key need a running app. A name must match
exactly one process; use --pid PID instead of --app to choose an exact process:
  type --pid 12345 "hello world"
type and key use background input by default: they do not activate the app,
move the pointer or change the clipboard. Commands wait for other Dure
input to the same process and yield to recent typing when it is frontmost.
Read the result after each action. Some apps ignore background input
or shortcuts. Success reports dispatch, not the app's resulting content.
Inspect the result. There is no automatic foreground fallback or input retry.
An action handled by the target app can itself open windows or change focus.
Use --foreground on type/key only when taking focus is intended. activate
always explicitly takes focus. Activation waits up to 5 seconds. Process
identity is checked before/after input and between characters in both modes;
foreground mode also checks focus. These checks are not atomic with dispatch.
Re-observe after uncertain input before retrying.
dure computer sends no input to Dure's own windows: activate, type and key
refuse a Dure app, by name or PID, and processes Dure is responsible for that
are not apps of their own; menu refuses a Dure app. They also refuse WebKit
helper processes: select the app instead.
Use either positional text/key or --text/--key, not both.
Use -- before literal arguments beginning with - (including --help):
  type --app Notes -- --help
--help and -h before -- print help without desktop actions.
Unknown options, extra arguments and unsupported keys are rejected.

Keys: one printable character, return/enter, tab, space, esc/escape,
delete/backspace, up, down, left, right, home, end, plus.
Modifiers: cmd/command, ctrl/control, alt/opt/option, shift.
Use + or plus for a literal +, and cmd+plus with a modifier.
Function keys such as F5 are not supported.
Printable keys must exist in the current ASCII-capable keyboard layout.
Use type for Unicode text.

type and key press keys as a keyboard does: each modifier is its own key
press, and type presses each character's key in that layout (with Shift as
needed). Other characters, such as other scripts, emoji and Option
characters, go as Unicode text, which apps that read physical keys (web VNC
and remote-desktop canvases) cannot receive. A remote session behind such a
page can still lose fast input; inspect the result.

Input needs Accessibility permission (Device Control and Data Access on macOS 27.0–27.2; System & App Protection Override on macOS 27.3+). Window and display captures need Screen Recording.`;

// `app`: a command with a "required" or "optional" app also takes it as its
// first argument. One with a "named" app takes it from --app alone, as its
// first argument is something else.
const COMMANDS = new Map([
  ["apps", { allowed: [] }],
  ["state", { allowed: ["--app"], app: "optional" }],
  ["activate", { allowed: ["--app", "--pid"], app: "required" }],
  ["type", { allowed: ["--app", "--pid", "--text", "--foreground", "--no-pointer"], app: "required" }],
  ["key", { allowed: ["--app", "--pid", "--key", "--foreground", "--no-pointer"], app: "required" }],
  ["menu", { allowed: ["--app"], app: "required" }],
  ["window", { allowed: ["--app", "--pid"], app: "target" }],
  ["tree", { allowed: ["--app", "--pid", "--full"], app: "target" }],
  ["press", { allowed: ["--app", "--pid", "--no-pointer"], app: "target" }],
  ["fill", { allowed: ["--app", "--pid", "--no-pointer"], app: "target" }],
  ["screenshot", { allowed: ["--app", "--display"], app: "named" }],
]);
const MODIFIERS = new Map([
  ["cmd", "command down"], ["command", "command down"],
  ["ctrl", "control down"], ["control", "control down"],
  ["alt", "option down"], ["opt", "option down"], ["option", "option down"],
  ["shift", "shift down"],
]);
const KEY_CODES = new Map([
  ["return", 36], ["enter", 36], ["tab", 48], ["space", 49],
  ["esc", 53], ["escape", 53], ["delete", 51], ["backspace", 51],
  ["up", 126], ["down", 125], ["left", 123], ["right", 124],
  ["home", 115], ["end", 119],
]);

function parseKey(key) {
  const parts = key === "+" ? ["plus"] : key.toLowerCase().split("+");
  const base = parts.pop();
  const modifiers = [];
  for (const part of parts) {
    const modifier = MODIFIERS.get(part);
    if (!modifier) throw new Error(`Unknown key modifier: ${JSON.stringify(part)}.`);
    if (modifiers.includes(modifier)) {
      throw new Error(`Duplicate key modifier: ${JSON.stringify(part)}.`);
    }
    modifiers.push(modifier);
  }
  const code = KEY_CODES.get(base);
  const character = base === "plus" ? "+" : base;
  if (
    code === undefined &&
    ([...character].length !== 1 || /[\p{C}\s]/u.test(character))
  ) {
    throw new Error(
      `Unsupported key: ${JSON.stringify(key)}. Use a named key or one printable character; use cmd+plus for Command-+.`,
    );
  }
  return { code, character, modifiers };
}

function isOption(argument) {
  return argument.startsWith("-") && argument !== "-";
}

export function parseComputerArgs(args) {
  const separator = args.indexOf("--");
  const optionArgs = separator < 0 ? args : args.slice(0, separator);
  // Help always wins before the literal separator, even after --text/--key.
  if (
    args.length === 0 || args[0] === "help" ||
    optionArgs.some((arg) => arg === "--help" || arg === "-h")
  ) {
    return { sub: "help" };
  }
  const [sub] = args;
  const command = COMMANDS.get(sub);
  if (!command) throw new Error(`Unknown computer command: ${sub}. See dure computer --help.`);
  const { allowed } = command;
  const options = new Map();
  const positional = [];
  for (let index = 1; index < args.length; index++) {
    const argument = args[index];
    if (argument === "--") {
      positional.push(...args.slice(index + 1));
      break;
    }
    if (!isOption(argument)) {
      positional.push(argument);
      continue;
    }
    if (!allowed.includes(argument)) {
      throw new Error(`Unknown option for computer ${sub}: ${argument}. Use -- before literal arguments beginning with -.`);
    }
    if (options.has(argument)) throw new Error(`Duplicate option: ${argument}.`);
    if (argument === "--foreground" || argument === "--full" || argument === "--no-pointer") {
      options.set(argument, true);
      continue;
    }
    const value = args[++index];
    if (value === undefined) throw new Error(missingOptionValue(argument));
    if (isOption(value)) {
      throw new Error(`${argument} requires a value. Use -- before literal arguments beginning with -.`);
    }
    options.set(argument, value);
  }

  // A number that takes the place of --app.
  const numberInstead = (name, lowest, highest, meaning) => {
    if (!options.has(name)) return undefined;
    const raw = options.get(name);
    if (!/^[1-9]\d*$/.test(raw) || Number(raw) < lowest || Number(raw) > highest) throw new Error(`${name} requires ${meaning}.`);
    if (options.has("--app")) throw new Error(`Choose either --app or ${name}, not both.`);
    return Number(raw);
  };
  const pid = numberInstead("--pid", 2, 2_147_483_647, "a positive process ID greater than 1");
  const display = numberInstead("--display", 1, 99, "a display number from dure computer state");
  let app = options.get("--app");
  if (command.app === "target" && pid === undefined && !app?.trim()) {
    throw new Error(`Use --app NAME or --pid PID for computer ${sub}.`);
  }
  if (app === undefined && pid === undefined && (command.app === "required" || command.app === "optional")) {
    app = positional.shift();
  }
  if (app === undefined ? command.app === "required" && pid === undefined : !app.trim()) {
    throw new Error(command.app === "named"
      ? "--app requires an app name."
      : "An app name is required (--app <name> or the first positional argument).");
  }
  const result = { sub, app, ...(pid === undefined ? {} : { pid }) };
  if (allowed.includes("--no-pointer")) result.pointer = !options.has("--no-pointer");
  if (sub === "tree") result.full = options.has("--full");
  if (sub === "press" || sub === "fill") {
    result.element = positional.shift();
    if (!result.element?.trim()) throw new Error(`Use a tree ID or exact label for computer ${sub}.`);
    if (sub === "fill") {
      result.text = positional.shift();
      if (result.text === undefined) throw new Error('Supply the replacement text or "" to clear the field.');
    }
  } else if (sub === "type" || sub === "key") {
    result.foreground = options.has("--foreground");
    const flag = sub === "type" ? "--text" : "--key";
    if (options.has(flag) && positional.length > 0) {
      throw new Error(`Use either ${flag} or positional ${sub === "type" ? "text" : "key"}, not both.`);
    }
    const value = options.get(flag) ?? (
      sub === "type" ? positional.splice(0).join(" ") : positional.shift()
    );
    if (!value) {
      throw new Error(sub === "type"
        ? "Text to type is required."
        : "A key is required (for example: return, tab, cmd+s).");
    }
    if (sub === "type") result.text = value;
    else {
      result.key = value;
      result.keyAction = parseKey(value);
    }
  } else if (sub === "menu") {
    result.menu = positional.shift();
    result.item = positional.shift();
    if (!result.menu || !result.item) {
      throw new Error("Usage: dure computer menu <app> <menu> <item> (or --app <app> <menu> <item>)");
    }
  } else if (sub === "screenshot" || sub === "window") {
    if (sub === "screenshot") result.display = display;
    result.path = positional.shift();
    if (result.path === "") throw new Error("Screenshot path must not be empty.");
  }
  if (positional.length > 0) throw new Error(`Too many arguments for computer ${sub}.`);
  return result;
}
