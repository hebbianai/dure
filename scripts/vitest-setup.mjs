// Loaded before every vitest script test (vitest.config.ts).
import { expect } from "vitest";

// toEqual walks a Buffer byte by byte, over 3 seconds a MiB on a CI machine, and
// several suites compare whole binaries. Two Buffers are equal when their bytes are.
expect.addEqualityTesters([
  (actual, expected) =>
    Buffer.isBuffer(actual) && Buffer.isBuffer(expected) ? actual.equals(expected) : undefined,
]);

// A test runs as it does in CI, not as the Agent whose terminal started it.
// In a Dure terminal these say that it runs in Hmux and name that Agent's own
// Session, inbox, provider hooks and exit report, which a fixture's backend
// does not know and a test must never write to. A test that needs one sets it.
const OWN_SESSION = new RegExp("^(?:HMUX|HMUX_(?:SESSION_ID|SESSION_NAME|WORKSPACE_ID|RUNNER_PRINCIPAL|RUNNER_INSTANCE|"
  + "CHANNEL_EPOCH|HOST_INSTANCE_ID|TERMINAL_EPOCH|PROVIDER_EXIT_DIAGNOSTIC_FILE)|DURE_AGENT_ID|DURE_ORCHESTRATION_\\w+|"
  + "DURE_[A-Z0-9]+_(?:HOOK_PATH|ORCHESTRATION|ORCHESTRATION_V2)|DURE_OPENCODE_REPORTER_PID)$");
for (const name of Object.keys(process.env)) {
  if (OWN_SESSION.test(name)) delete process.env[name];
}
