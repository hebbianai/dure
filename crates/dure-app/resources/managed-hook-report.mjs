import { execFile } from "node:child_process";
import { isAbsolute } from "node:path";

const fenceKeys = ["workspace_id", "session_id", "runner_principal", "runner_instance",
  "channel_epoch", "host_instance_id", "terminal_epoch"];

/** The exact Host fence this process inherited, or nothing if incomplete. */
export function managedFence(environment) {
  const fence = Object.fromEntries(fenceKeys.map((key) => [key, environment[`HMUX_${key.toUpperCase()}`]]));
  return fenceKeys.every((key) => typeof fence[key] === "string" && fence[key]) ? fence : undefined;
}

/** The request that gives `report` to the fenced Host. Working and
 * background-work reports hold the longest lease the Host grants
 * (`AGENT_STATE_REPORT_MAX_WORKING_TTL_MS`): the provider's next event or its
 * exit ends it. `schemaVersion` matches `ManagedAgentStateObservation::schema_version`
 * in `hmux-runtime-contract` (3 for `background_work`, 2 for `causality`, 1 otherwise).
 * `announcedByProcess` is the provider process that moved to the report's
 * conversation; the broker lets the Host follow only its own provider's. */
export function managedStateReport(fence, report, announcedByProcess = undefined) {
  const schemaVersion = report.background_work === true ? 3
    : report.causality !== undefined && report.causality !== null ? 2
    : 1;
  return {
    schema: "hmux-managed-agent-state-report-v1", schemaVersion, expectedFence: fence,
    report: { identity_only: false, ...report,
      ...(report.activity === "working" || report.background_work === true ? { working_ttl_ms: "86400000" } : {}) },
    ...(announcedByProcess === undefined ? {} : { announcedByProcess }),
  };
}

/** A broker refusal code that is safe to log in `failureName` without quoting arbitrary text. */
const refusalCodePattern = /^[a-z][a-z0-9_]{0,63}$/u;

/** Delivers one fenced state report to the Host through the channel runtime. */
export async function sendManagedReport(runtime, request) {
  if (!isAbsolute(runtime)) return;
  const payload = Buffer.from(JSON.stringify(request));
  const frame = Buffer.alloc(4 + payload.length);
  frame.writeUInt32BE(payload.length); payload.copy(frame, 4);
  await new Promise((resolve, reject) => {
    const child = execFile(runtime, ["--no-autostart", "internal-hmux-managed-agent-state-report"],
      { timeout: 2000, maxBuffer: 64 * 1024, encoding: "buffer" },
      (error, output) => {
        if (error) return reject(error);
        try {
          const result = JSON.parse(output.subarray(4).toString());
          if (result.state !== "completed") {
            const refused = new Error("Provider Host report was refused");
            if (typeof result.payload?.code === "string" && refusalCodePattern.test(result.payload.code)) {
              refused.code = result.payload.code;
            }
            throw refused;
          }
          resolve();
        } catch (failure) { reject(failure); }
      });
    child.stdin.on("error", reject);
    child.stdin.end(frame);
  });
}

/**
 * Why a turn failed, from a StopFailure hook's `error` in the vocabulary
 * Claude Code documents (https://code.claude.com/docs/en/hooks#stopfailure)
 * and the CLIs built on it keep: `rate_limit` is a 429, a used-up quota among
 * them, and `billing_error` the account's credits or plan. Any other error, or
 * none, is a provider error, as Claude's own hook reads it, except
 * `authentication_failed`: a failed sign-in is no provider error, and a hook's
 * `turn_failure` has no sign-out, so it gets nothing. The Host keeps the
 * reason as the turn's `turn_failure`: a limit moves the agent to another
 * account at once, and a later failure replaces an earlier one instead of
 * leaving that one's limit standing.
 */
export function stopFailureReason(error) {
  if (error === "rate_limit") return "rate_limit";
  if (error === "billing_error") return "usage_limit";
  if (error === "authentication_failed") return undefined;
  return "provider_error";
}

/**
 * Why a turn the provider refused failed, from its HTTP status when the
 * provider says nothing more exact: 402 is out of credits or over the plan,
 * 429 the rate limit, 401 a sign-in that is gone, which gets nothing as a
 * hook's `turn_failure` has no sign-out, and any other status a provider
 * error. The rule of `AgentTurnFailureReasonV1::from_http_status`.
 */
export function httpStatusReason(status) {
  if (status === 402) return "usage_limit";
  if (status === 429) return "rate_limit";
  if (status === 401) return undefined;
  return "provider_error";
}

// Names the failure without its message: parser and transport messages can quote hook input or stderr.
function failureName(error) {
  return error?.code ?? error?.name ?? "unknown";
}

/** Reports the hook event on stdin through `normalize`, and hands it to
 * `observe` too when one is given. Return the event and request only after the
 * broker accepted the report, or with `unanswered` when it didn't answer in
 * time and may have. The provider always gets the same empty answer. */
export async function reportManagedHook(runtime, normalize, label, observe = undefined) {
  try {
    process.stdin.setEncoding("utf8");
    let input = "";
    for await (const bytes of process.stdin) {
      input += bytes;
      if (Buffer.byteLength(input) > 1024 * 1024) throw new Error("Provider hook input exceeds the report limit");
    }
    let event;
    try {
      event = JSON.parse(input);
    } catch (error) {
      process.stderr.write(`Dure ${label} lifecycle: hook input is not JSON (${failureName(error)})\n`);
      return;
    }
    try {
      const request = normalize(event, process.env);
      if (request && isAbsolute(runtime)) {
        try {
          await sendManagedReport(runtime, request);
        } catch (error) {
          if (!error.killed) throw error;
          process.stderr.write(`Dure ${label} lifecycle: no answer to the report in time\n`);
          return { event, request, unanswered: true };
        }
        return { event, request };
      }
    } finally {
      if (observe) await observe(event, process.env);
    }
  } catch (error) {
    process.stderr.write(`Dure ${label} lifecycle: lifecycle report failed (${failureName(error)})\n`);
  } finally {
    // A lifecycle observer must not approve, reject or rewrite provider work.
    process.stdout.write("{}");
  }
}
