import { mkdirSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import {
  inspectRuntimeIdentity,
  permissionAttributionHint,
  readProcessTable,
  readResponsibleProcessId,
} from "./app-bundle-identity.mjs";
import { appRootDirectory, ensureAppRoot, loadAppControlDescriptor } from "./app-control-location.mjs";
import { callerAgent } from "./caller-agent.mjs";
import { agentDisplayName } from "./client-registry.mjs";
import { COMPUTER_HELP, parseComputerArgs } from "./computer-options.mjs";
import { runMacComputerInput } from "./macos-computer-input.mjs";
import { captureOptions, describeTree, desktopState } from "./macos-desktop.mjs";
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

/** The permission whose absence this osascript error reports, if any. */
function missingPermission(stderr) {
  if (/\(-1743\)/.test(stderr)) return "Automation";
  return /\(-25211\)|assistive access/i.test(stderr) ? "Accessibility" : undefined;
}

/** Runs the command and answers what it prints. */
function runSubcommand(options, controlDirectory) {
  const { sub, app } = options;
  const denied = (message) => new Error(message + permissionAttribution(controlDirectory));
  const osa = (script, language = []) => {
    const result = spawnSync("osascript", [...language, "-e", script], { encoding: "utf8", timeout: 15_000 });
    if (result.status !== 0) {
      const cause = result.stderr?.trim() || `osascript failed${result.error?.code ? ` (${result.error.code})` : ""}`;
      const permission = missingPermission(cause);
      throw permission === undefined
        ? new Error(cause)
        : denied(`${cause}\n(${permission} permission is required: System Settings > Privacy & Security > ${permission})`);
    }
    return result.stdout.trim();
  };
  switch (sub) {
    case "apps":
      return osa('tell application "System Events" to get name of (every process whose background only is false)')
        .split(", ").join("\n");
    case "state":
      return desktopState(options, osa);
    case "tree":
    case "press":
    case "fill":
    case "menu":
    case "activate":
    case "type":
    case "key": {
      let receipt;
      try {
        if (process.platform === "darwin" && (sub !== "tree" || options.full)) {
          const root = appRootDirectory();
          ensureAppRoot(root);
          options.lockRoot = join(root, "computer-input");
        }
        receipt = runMacComputerInput(options);
      } catch (error) {
        throw /permission/i.test(error.message) ? denied(error.message) : error;
      }
      if (sub === "tree") return describeTree(receipt.tree, app ?? `PID ${receipt.pid}`);
      if (sub === "menu") return `\x1b[32m✓\x1b[0m ${app}: ${options.menu} > ${options.item}`;
      if (sub === "press" || sub === "fill") {
        return `${sub === "press" ? "Observed a change after pressing" : "Verified the field value in"} ${app ?? "app"} (PID ${receipt.pid})`;
      }
      const action = sub === "activate" ? "Activated" : `Dispatched ${receipt.focusMode} input to`;
      return `${action} ${app ?? "app"} (PID ${receipt.pid})`;
    }
    case "window":
    case "screenshot": {
      const selector = captureOptions(options, osa);
      if (!options.path) mkdirSync(controlDirectory, { recursive: true, mode: 0o700 });
      const path = options.path ?? join(controlDirectory, `${sub}-${Date.now()}.png`);
      // A literal path after -- must not become a screencapture option.
      const result = spawnSync(
        "screencapture",
        ["-x", ...selector, resolve(path)],
        { encoding: "utf8" },
      );
      if (result.status !== 0) throw denied("screencapture failed (Screen Recording permission may be required).");
      return path;
    }
  }
}

/** `dure computer` with the words after it. */
export async function runComputerCommand(args, { controlDirectory, loadRegistry, fail }) {
  let output;
  try {
    const options = parseComputerArgs(args);
    if (options.pointer && process.env.DURE_COMPUTER_POINTER !== "0") {
      // An unavailable registry must not block local desktop input.
      const caller = await callerAgent({ loadRegistry }).catch(() => undefined);
      const name = caller?.agents.length === 1 ? agentDisplayName(caller.agents[0]) : undefined;
      options.pointer = (name || `Dure · ${process.pid}`).replace(/[\p{Cc}\p{Cf}]/gu, " ").slice(0, 48);
    } else {
      delete options.pointer;
    }
    output = options.sub === "help" ? COMPUTER_HELP : runSubcommand(options, controlDirectory);
  } catch (error) {
    fail(error.message);
  }
  process.stdout.write(`${output}\n`);
}
