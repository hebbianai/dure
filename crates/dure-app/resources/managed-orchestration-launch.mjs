import { execFile } from "node:child_process";
import { isAbsolute } from "node:path";

/** The orchestration commands this launch selected; none outside one. */
export function managedOrchestrationLaunch(variable, environment) {
  const value = environment[variable];
  if (typeof value !== "string" || value === "") return undefined;
  const launch = JSON.parse(value);
  const command = (entry) => typeof entry?.command === "string" && isAbsolute(entry.command)
    && Array.isArray(entry.args) && entry.args.every((argument) => typeof argument === "string");
  if (launch?.schemaVersion !== 1 || !command(launch.mcp) || !command(launch.lifecycle)) {
    throw new Error(`${variable} does not name the orchestration commands`);
  }
  return launch;
}

function runLifecycle(command, args, environment) {
  return new Promise((resolve, reject) => {
    execFile(command, args, { env: environment, timeout: 25_000, maxBuffer: 1024 * 1024 }, (error, _output, diagnostics) => {
      // Only the first line: the failure, never the context it carried.
      if (error) reject(new Error(String(diagnostics).trim().split("\n")[0] || error.message));
      else resolve();
    });
  });
}

/** A restart's new Session is bound to its agent only after launch. Retry
 * enrollment for at most about four and a half minutes, including each
 * attempt's 25 s timeout. The lifecycle owns the idempotent inbox operation. */
const LAUNCH_RETRY_MS = Object.freeze([500, 1_000, 2_000, 4_000, 8_000, 15_000, 30_000]);
const wait = (ms) => new Promise((resolve) => { setTimeout(resolve, ms); });

export async function enrollManagedLaunch(variable, environment, run = runLifecycle,
  waits = LAUNCH_RETRY_MS, sleep = wait) {
  const launch = managedOrchestrationLaunch(variable, environment);
  if (!launch) return;
  for (let attempt = 0; ; attempt += 1) {
    try {
      await run(launch.lifecycle.command, launch.lifecycle.args, environment);
      return;
    } catch (error) {
      if (attempt >= waits.length) throw error;
      await sleep(waits[attempt]);
    }
  }
}
