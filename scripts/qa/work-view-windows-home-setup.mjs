import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import path from "node:path";
import { claudeTranscriptPath, endedAgent } from "./lib/work-fixture-agents.mjs";

// The agents the Work view windows QA shows, and their Claude transcripts,
// written into the disposable HOME before the app starts. Every agent is
// bound to a session the discovery root never had. The main window's
// observer records the ended ones' exits; the probe holds the live one's
// working state in the main window, as its semantic stream would.

const required = (name) => {
  const value = process.env[name]?.trim();
  if (!value) throw new Error(`${name} is required`);
  return value;
};

const home = realpathSync(required("HOME"));
if (home !== realpathSync(path.join(required("DURE_QA_STATE_ROOT"), "home"))) {
  throw new Error("Work view windows QA HOME escaped its isolated root");
}

const LIVE = endedAgent(home, "qa-windows-live", "Tighten the release checklist", "claude");
const ENDED = endedAgent(home, "qa-windows-ended", "Migrate the sessions table", "claude");
const NOTES = endedAgent(home, "qa-windows-notes", "Write the release notes", "claude");

const user = (text, at) => ({
  type: "user",
  timestamp: at,
  origin: { kind: "human" },
  message: { role: "user", content: text },
});
const answer = (text, at) => ({
  type: "assistant",
  timestamp: at,
  message: { role: "assistant", content: [{ type: "text", text }], stop_reason: "end_turn" },
});

const TRANSCRIPTS = new Map([
  [LIVE, [
    user("Which release steps still run by hand?", "2026-11-29T09:00:00Z"),
    answer("Two: tagging the release and uploading the archive. Building, signing and the changelog already run in CI.", "2026-11-29T09:00:20Z"),
    user("Move the tag after the upload so a failed upload leaves no tag behind.", "2026-11-29T09:01:00Z"),
  ]],
  [ENDED, [
    user("Migrate the sessions table to the new schema without downtime.", "2026-11-29T08:00:00Z"),
    answer("Added the new columns as nullable, backfilled them in batches of 5,000 rows, then switched reads over. The old columns stay until the next release.", "2026-11-29T08:04:00Z"),
    user("How long did the backfill take?", "2026-11-29T08:05:00Z"),
    answer("Eleven minutes for 2.3 million rows, with replication lag under a second throughout.", "2026-11-29T08:05:10Z"),
  ]],
  [NOTES, [
    user("Write the release notes for 0.2.77.", "2026-11-29T07:00:00Z"),
    answer("Done: four fixes and two improvements, grouped by area, with the upgrade note at the top.", "2026-11-29T07:02:00Z"),
  ]],
]);
for (const [agent, records] of TRANSCRIPTS) {
  const file = claudeTranscriptPath(home, agent);
  mkdirSync(path.dirname(file), { recursive: true, mode: 0o700 });
  writeFileSync(
    file,
    records.map((record) => `${JSON.stringify({ ...record, sessionId: agent.conversationId })}\n`).join(""),
    { mode: 0o600 },
  );
}

writeFileSync(
  path.join(home, "work-view-windows-fixture.json"),
  JSON.stringify({
    agents: [LIVE, ENDED, NOTES],
    live: LIVE.id,
    ended: [ENDED.id, NOTES.id],
    // What the live agent's Host would report: working in the generation its
    // binding records.
    liveState: {
      terminalEpoch: LIVE.runtimeBinding.stopFence.terminalEpoch,
      revision: "7",
      observedThroughOutputSeq: "7",
      lifecycle: "running",
      activity: "working",
      attention: "none",
      source: "provider_event",
    },
    // A line of each conversation the detail shows once it reads it.
    lines: {
      [LIVE.id]: "Move the tag after the upload",
      [ENDED.id]: "Eleven minutes for 2.3 million rows",
    },
  }),
  { mode: 0o600 },
);
