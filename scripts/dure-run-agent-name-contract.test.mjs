import { readFileSync } from "node:fs";
import { expect, test } from "vitest";
import { defaultAgentRunName } from "../cli/lib/agent-run.mjs";

// The control plane tells a name Dure made up from one a caller gave by the
// digest of the Run's retry key the made-up name ends in
// (`crates/dure-app/control-plane/src/agent_spawn_api/agent_name.rs`). Both
// read these vectors, so the CLI's names and that rule can't drift apart.
const vectors = JSON.parse(
  readFileSync(
    new URL("../crates/dure-app/control-plane/testdata/dure-made-up-agent-names-v1.json", import.meta.url),
    "utf8",
  ),
);

test("the names dure run and runs resume make up, and those Dure Tag made up, are the ones the control plane recognizes", () => {
  expect(vectors.schemaVersion).toBe(1);
  expect(vectors.madeUpAgentNames.length).toBeGreaterThan(0);
  for (const { providerId, idempotencyKey, agentName } of vectors.madeUpAgentNames) {
    expect(defaultAgentRunName(providerId, idempotencyKey)).toBe(agentName);
  }
});
