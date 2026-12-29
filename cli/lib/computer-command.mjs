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
import {
  formatAutomationDenied,
  formatControlPermissionRequired,
  formatPermissionPromptTimeout,
  readMacosControlPermissionPage,
} from "./macos-computer-permissions.mjs";
import { captureOptions, describeTree, desktopState, visibleApps } from "./macos-desktop.mjs";
import { spawn, spawnSync } from "./program-launch.mjs";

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

/** Triggers macOS's System Events Automation prompt without blocking the CLI
 *  or killing the child while the person reads the dialog. */
function promptAutomationInBackground() {
  if (process.platform !== "darwin") return;
  try {
    const child = spawn(
      "osascript",
      ["-e", 'tell application "System Events" to return 1'],
      { detached: true, stdio: "ignore" },
    );
    child.on?.("error", () => {});
    child.unref();
  } catch {
    // Missing or unavailable osascript is already reported by the caller's error.
  }
}

/** Classifies a permission failure from osascript or JXA and adds bundle attribution. */
function enrichPermissionError(error, denied) {
  const message = String(error?.message ?? error);
  if (message.includes("computer_permission_prompt_open")) {
    if (/System Events \(Automation\)/.test(message)) promptAutomationInBackground();
    return denied(message);
  }
  if (message.includes("computer_permission_denied") || /permission/i.test(message)) {
    return denied(message);
  }
  if (/\(-1743\)/.test(message)) {
    // Not a refusal: computer_permission_denied
    return denied(`computer_permission_denied: ${formatAutomationDenied(message)}`);
  }
  if (/\(-25211\)|assistive access/i.test(message)) {
    // Not a refusal: computer_permission_denied
    return denied(`computer_permission_denied: ${formatControlPermissionRequired(readMacosControlPermissionPage(), "", message)}`);
  }
  return error;
}

/** Runs the command and answers what it prints. */
function runSubcommand(options, controlDirectory) {
  const { sub, app } = options;
  const denied = (message) => new Error(message + permissionAttribution(controlDirectory));
  const osa = (script, language = []) => {
    const result = spawnSync("osascript", [...language, "-e", script], { encoding: "utf8", timeout: 15_000 });
    if (result.status !== 0) {
      if (result.error?.code === "ETIMEDOUT") {
        throw denied(formatPermissionPromptTimeout());
      }
      const cause = result.stderr?.trim() || `osascript failed${result.error?.code ? ` (${result.error.code})` : ""}`;
      throw enrichPermissionError(new Error(cause), denied);
    }
    return result.stdout.trim();
  };
  switch (sub) {
    case "apps":
      return visibleApps(osa);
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
        throw enrichPermissionError(error, denied);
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
