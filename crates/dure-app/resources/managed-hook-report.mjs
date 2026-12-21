import { execFile } from "node:child_process";
import { isAbsolute } from "node:path";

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
          if (result.state !== "completed") throw new Error("Provider Host report was refused");
          resolve();
        } catch (failure) { reject(failure); }
      });
    child.stdin.on("error", reject);
    child.stdin.end(frame);
  });
}

/**
 * The account limit a turn stopped at, from a StopFailure hook's `error` in
 * the vocabulary Claude Code documents
 * (https://code.claude.com/docs/en/hooks#stopfailure) and the CLIs built on it
 * keep: `rate_limit` is a 429, a used-up quota among them, and `billing_error`
 * the account's credits or plan. Nothing for any other error. The Host keeps
 * it as the turn's `turn_failure`, so a move to another account goes at once
 * instead of waiting for the person.
 */
export function stopFailureLimit(error) {
  if (error === "rate_limit") return "rate_limit";
  if (error === "billing_error") return "usage_limit";
  return undefined;
}

/**
 * The account limit an HTTP status names when the provider says nothing more
 * exact: 402 is out of credits or over the plan, 429 the rate limit. The rule
 * of `AgentTurnFailureReasonV1::from_http_status`.
 */
export function httpStatusLimit(status) {
  if (status === 402) return "usage_limit";
  if (status === 429) return "rate_limit";
  return undefined;
}

// Names the failure without its message: parser and transport messages can quote hook input or stderr.
function failureName(error) {
  return error?.code ?? error?.name ?? "unknown";
}

/** Reports the hook event on stdin through `normalize`, and hands it to
 * `observe` too when one is given; neither can change what the hook answers. */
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
      if (request) await sendManagedReport(runtime, request);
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
