import fs from "node:fs";
import { ORCHESTRATION_CLIENT_CAPABILITIES } from "./orchestration-client.mjs";
import {
  immutableOrchestrationIdleWorker,
  loadBundledOrchestrationPayload,
  readDureCliIdentity,
} from "./orchestration-integration-bundle.mjs";

/** Providers whose orchestration integration arrives with each launch Dure
 * makes, and the launch variable that carries it. Dure's launcher prints it
 * with `dure integration launch` (`orchestrationLaunchIntegration`), so
 * the provider finds the server through Dure's plugin, whose session-start
 * hook runs the same lifecycle command as the other providers. */
const LAUNCH_VARIABLES = Object.freeze({
  // An older channel's launch sets DURE_ANTIGRAVITY_HOOK_PATH instead, and
  // has no inbox, even when it inherited this launch's variable. Launches
  // with the native relay plugin carry DURE_ANTIGRAVITY_ORCHESTRATION_V2;
  // older channels and legacy fallback launches carry DURE_ANTIGRAVITY_ORCHESTRATION,
  // checked first so a nested older launch selects its own receipt.
  antigravity: Object.freeze({
    variables: Object.freeze(["DURE_ANTIGRAVITY_ORCHESTRATION", "DURE_ANTIGRAVITY_ORCHESTRATION_V2"]),
    olderLaunch: "DURE_ANTIGRAVITY_HOOK_PATH",
    firstBackendRelease: "0.2.139",
  }),
  // Re-check before landing: a release cut without this launcher must not
  // admit a Run whose selected inbox could never receive its messages.
  cursor: Object.freeze({
    variables: Object.freeze(["DURE_CURSOR_ORCHESTRATION"]),
    olderLaunch: "DURE_CURSOR_HOOK_PATH",
    firstBackendRelease: "0.3.6",
  }),
});
export const LAUNCH_ORCHESTRATION_PROVIDERS = Object.freeze(Object.keys(LAUNCH_VARIABLES));
export const launchOrchestrationFirstRelease = (provider) => LAUNCH_VARIABLES[provider]?.firstBackendRelease;
const CHANNEL = /^[A-Za-z0-9][A-Za-z0-9._:+/@-]{0,255}$/;
const USAGE = `Usage: dure integration launch --provider ${LAUNCH_ORCHESTRATION_PROVIDERS.join("|")}`;

/** The receipt the MCP server and the session-start command carry. */
export function integrationReceiptOf(receipt) {
  return {
    schemaVersion: 1,
    provider: receipt.provider,
    version: receipt.version,
    digest: receipt.digest,
    channel: receipt.channel,
    capabilities: receipt.capabilities,
  };
}

/** The native relay that keeps the catalogue and starts the worker on demand. */
export function mcpRelay(worker, runtimeExecutable, integrationReceipt) {
  return {
    command: worker.executable,
    args: [
      "mcp-stdio-relay",
      "--node", runtimeExecutable,
      "--worker", worker.worker,
      "--catalogue", worker.catalogue,
      "--receipt-json", JSON.stringify(integrationReceipt),
    ],
  };
}

/**
 * The orchestration integration one launch of `provider` delivers, from this
 * CLI's own immutable files: the receipt, the dure-orchestration MCP server
 * that Claude and Codex run too, and the session-start command that opens
 * the Session's durable inbox. Each takes the receipt as an argument, so
 * nothing is written anywhere.
 */
export function orchestrationLaunchIntegration({ cliScriptPath, channel, provider }) {
  if (!LAUNCH_ORCHESTRATION_PROVIDERS.includes(provider)) {
    throw new Error(`${provider ?? "this provider"} has no launch-delivered orchestration integration`);
  }
  if (typeof channel !== "string" || !CHANNEL.test(channel)) throw new Error("channel is invalid");
  const payload = loadBundledOrchestrationPayload(cliScriptPath);
  const receipt = integrationReceiptOf({
    provider,
    version: readDureCliIdentity(cliScriptPath).version,
    digest: payload.digest,
    channel,
    capabilities: ORCHESTRATION_CLIENT_CAPABILITIES,
  });
  const runtimeExecutable = fs.realpathSync(process.execPath);
  const module = (name) => payload.files.find(([file]) => file === name)[1];
  const worker = immutableOrchestrationIdleWorker(cliScriptPath);
  return {
    schemaVersion: 1,
    receipt,
    mcp: worker
      ? mcpRelay(worker, runtimeExecutable, receipt)
      : {
          command: runtimeExecutable,
          args: [module("orchestration-mcp-server.mjs"), "--receipt-json", JSON.stringify(receipt)],
        },
    lifecycle: {
      command: runtimeExecutable,
      args: [
        module("orchestration-lifecycle.mjs"),
        "--event", "session_start",
        "--receipt-json", JSON.stringify(receipt),
      ],
    },
  };
}

/** The receipt of the integration `provider`'s launch delivered to this
 * process, if any. */
export function launchOrchestrationReceipt(provider, environment) {
  if (!Object.hasOwn(LAUNCH_VARIABLES, provider)) return undefined;
  const { variables, olderLaunch } = LAUNCH_VARIABLES[provider];
  if (olderLaunch && environment[olderLaunch]) return undefined;
  const variable = variables.find((name) => typeof environment[name] === "string" && environment[name] !== "");
  if (!variable) return undefined;
  try {
    const launch = JSON.parse(environment[variable]);
    return launch?.schemaVersion === 1 && launch.receipt?.provider === provider
      ? launch.receipt
      : undefined;
  } catch {
    return undefined;
  }
}

/** `dure integration launch --provider <id>`: the one JSON line Dure's
 * launcher of that provider reads into the launch's environment. */
export function runIntegrationLaunchCommand(opts, {
  cliScriptPath,
  channel,
  fail,
  write = (text) => process.stdout.write(text),
}) {
  if (opts.rest.length > 1 || !opts.provider || opts.global || opts.remote || opts.backendSpecified ||
      opts.installRoot !== undefined || opts.transportRef !== undefined) {
    return fail(USAGE);
  }
  let launch;
  try {
    launch = orchestrationLaunchIntegration({ cliScriptPath, channel, provider: opts.provider });
  } catch (error) {
    return fail(error instanceof Error ? error.message : String(error));
  }
  write(`${JSON.stringify(launch)}\n`);
}
