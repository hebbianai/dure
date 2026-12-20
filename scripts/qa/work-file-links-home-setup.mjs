import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import path from "node:path";
import { claudeTranscriptPath, endedAgent } from "./lib/work-fixture-agents.mjs";

// The Work file links QA's agents and their Claude transcripts, written into
// the disposable HOME before the app starts: answers that name files the way
// agents write them, in their words, in backticks and in code blocks, and one
// whose words only look like paths. No real transcript content is used.

const required = (name) => {
  const value = process.env[name]?.trim();
  if (!value) throw new Error(`${name} is required`);
  return value;
};

const home = realpathSync(required("HOME"));
if (home !== realpathSync(path.join(required("DURE_QA_STATE_ROOT"), "home"))) {
  throw new Error("Work file links HOME escaped its isolated root");
}

const user = (text) => ({
  type: "user",
  timestamp: "2026-12-21T09:00:00Z",
  origin: { kind: "human" },
  message: { role: "user", content: text },
});
const answer = (text) => ({
  type: "assistant",
  timestamp: "2026-12-21T09:00:05Z",
  message: { role: "assistant", content: [{ type: "text", text }], stop_reason: "end_turn" },
});

const FEW = endedAgent(home, "qa-links-few", "Review the billing brief", "claude");
const MANY = endedAgent(home, "qa-links-many", "Rename the billing flags", "claude");
const NONE = endedAgent(home, "qa-links-none", "Check the release notes", "claude");

const BRIEF = path.join(home, ".dure", "chat-attachments", "qa", "billing-brief.pdf");
mkdirSync(path.dirname(BRIEF), { recursive: true, mode: 0o700 });
writeFileSync(BRIEF, "%PDF-1.4\n", { mode: 0o600 });

const TRANSCRIPTS = new Map([
  [FEW, [
    // A file the person sent, as the composer references Dure's copy of it.
    user(`Where did you put the review of this brief?\n\nRead the attached image 1 before starting: ${BRIEF}`),
    answer([
      "The whole review is in ~/briefs/review.md, and the one fix it asks for is in `app/billing/invoice.ts:42`.",
      "",
      "To read it next to the diff:",
      "",
      "```sh",
      "open ~/briefs/review.md",
      "```",
    ].join("\n")),
  ]],
  [MANY, [
    user("Which files did the rename touch?"),
    answer([
      "Renamed the flags in nine files:",
      "",
      "- `app/billing/flags.ts:12` (the names)",
      "- `app/billing/invoice.ts:42` and `app/billing/invoice.test.ts`",
      "- app/billing/plans/annual.ts and app/billing/plans/monthly.ts",
      "- **docs/billing/flags.md**, with the old names under *docs/billing/legacy.md*",
      "",
      "| File | Change |",
      "| --- | --- |",
      "| `scripts/migrate-flags.mjs` | reads the old names once |",
      "| config/billing.json:3 | the default plan |",
      "",
      "The notes for the release are in ~/notes/release.md; `README.md` needed no change.",
    ].join("\n")),
  ]],
  [NONE, [
    user("Are the release notes right?"),
    answer(
      "Yes. They use the billing.* names, e.g. `billing.annual`, list Node.js 22 and v0.2.153, serve `/api/v1/plans` from `db.local:5432`, cover docs/billing/*.md and link https://example.com/docs/billing.md for the and/or rules of 24/7 plans.",
    ),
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
  path.join(home, "work-file-links-fixture.json"),
  JSON.stringify({ agents: [FEW, MANY, NONE], few: FEW.id, many: MANY.id, none: NONE.id }),
  { mode: 0o600 },
);
