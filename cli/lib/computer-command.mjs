import { homedir } from "node:os";
import { join, resolve } from "node:path";
import {
  inspectRuntimeIdentity,
  permissionAttributionHint,
  readProcessTable,
  readResponsibleProcessId,
} from "./app-bundle-identity.mjs";
import { loadAppControlDescriptor } from "./app-control-location.mjs";
import { COMPUTER_HELP, parseComputerArgs } from "./computer-options.mjs";
import { clickMacMenu, runMacComputerInput } from "./macos-computer-input.mjs";
import { desktopState, displayToCapture } from "./macos-desktop.mjs";
import { spawnSync } from "./program-launch.mjs";

// macOS checks a session's privacy access against the Dure copy that started
// the session, which can differ from the app the user granted access to.
function permissionAttribution(controlDirectory) {
  try {
    const descriptor = loadAppControlDescriptor(controlDirectory);
    const hint = permissionAttributionHint(inspectRuntimeIdentity({
      home: homedir(),
      appProcessId: Number.isSafeInteger(descriptor?.processId) ? descriptor.processId : null,
      sessionProcessId: process.pid,
      responsibleProcessId: readResponsibleProcessId(process.pid),
      processes: readProcessTable(),
    }));
    return hint ? `\n${hint}` : "";
  } catch {
    return "";
  }
}

/** Runs the command and answers what it prints. */
function runSubcommand(options, controlDirectory) {
  const { sub, app } = options;
  const denied = (message) => new Error(message + permissionAttribution(controlDirectory));
  const osa = (script, language = []) => {
    const result = spawnSync("osascript", [...language, "-e", script], { encoding: "utf8", timeout: 15_000 });
    if (result.status !== 0) {
      throw denied(`${(result.stderr || "osascript failed").trim()}\n(Accessibility permission may be required: System Settings > Privacy & Security > Accessibility)`);
    }
    return result.stdout.trim();
  };
  switch (sub) {
    case "apps":
      return osa('tell application "System Events" to get name of (every process whose background only is false)')
        .split(", ").join("\n");
    case "state":
      return desktopState(options, osa);
    case "activate":
    case "type":
    case "key": {
      let receipt;
      try {
        receipt = runMacComputerInput(options);
      } catch (error) {
        throw /permission/i.test(error.message) ? denied(error.message) : error;
      }
      const action = sub === "activate" ? "Activated" : `Dispatched ${receipt.focusMode} input to`;
      return `${action} ${app ?? "app"} (PID ${receipt.pid})`;
    }
    case "menu":
      clickMacMenu(options, osa);
      return `\x1b[32m✓\x1b[0m ${app}: ${options.menu} > ${options.item}`;
    case "screenshot": {
      const display = displayToCapture(options, osa);
      const path = options.path ?? join(controlDirectory, `screenshot-${Date.now()}.png`);
      // A literal path after -- must not become a screencapture option.
      const result = spawnSync(
        "screencapture",
        ["-x", ...(display === undefined ? [] : ["-D", String(display)]), resolve(path)],
        { encoding: "utf8" },
      );
      if (result.status !== 0) throw denied("screencapture failed (Screen Recording permission may be required).");
      return path;
    }
  }
}

/** `dure computer` with the words after it. */
export function runComputerCommand(args, { controlDirectory, fail }) {
  let output;
  try {
    const options = parseComputerArgs(args);
    output = options.sub === "help" ? COMPUTER_HELP : runSubcommand(options, controlDirectory);
  } catch (error) {
    fail(error.message);
  }
  process.stdout.write(`${output}\n`);
}
