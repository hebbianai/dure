import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import path from "node:path";
import { claudeTranscriptPath, endedAgent } from "./lib/work-fixture-agents.mjs";

// The conversation rhythm QA's agents and their Claude transcripts, written
// into the disposable HOME before the app starts: ended Claude agents with a
// short and a long conversation, which the app reads through its own
// transcript reader. The probe draws the long one in Chat as well. The
// conversation is written here; no real transcript content is used.

const required = (name) => {
  const value = process.env[name]?.trim();
  if (!value) throw new Error(`${name} is required`);
  return value;
};

const home = realpathSync(required("HOME"));
if (home !== realpathSync(path.join(required("DURE_QA_STATE_ROOT"), "home"))) {
  throw new Error("Conversation rhythm HOME escaped its isolated root");
}

/** Turns of a conversation as a person and Claude wrote them: answers of one
 * line and of paragraphs, and answers that start or end with a code block, a
 * tight list or a loose one, whose edge margins must not add to the space
 * between turns. The last turns hold those edges, so a view scrolled to the
 * end measures them. */
const CONVERSATION = [
  ["The settings page takes four seconds to open. Can you find out why?",
    "It reads every provider's account file on open, one after another. The slowest is the usage history, which parses the whole log each time."],
  ["Can we read them at once instead?",
    "Yes. I changed the loader to start all four reads together and wait for them as a group.\n\nThe page now opens in about 600 ms on the same machine. The usage history is still the slowest read, so I left a note on it."],
  ["What would make the usage history fast?",
    "Three options, from least to most work:\n\n- Cache the parsed totals next to the log and reread only new lines.\n- Keep a running total in memory while the app is open.\n- Move usage into the database the app already keeps.\n\nThe first one is a small change and covers the slow open."],
  ["Do the first one.",
    "Done. The totals now live in `usage-totals.json` beside the log, with the byte offset they were read through:\n\n```ts\nconst cached = await readTotals(dir);\nconst fresh = await parseLog(log, cached.offset);\nawait writeTotals(dir, merge(cached, fresh));\n```\n\nA cold open still parses the whole log once."],
  ["Add a test for a log that was truncated.",
    "Added `reads a truncated log from the start`. It writes totals at an offset past the end of a shorter log and checks that the loader starts over instead of skipping lines."],
  ["Run the whole settings suite.",
    "- All 48 tests pass.\n- One test printed a deprecation warning from the date library; it does not fail."],
  ["Fix the warning too.",
    "```ts\nconst at = parseISO(value);\n```\n\nThat call got a string where it expects a Date. I parse once at the boundary now:\n\n- the warning is gone\n- the 48 tests still pass"],
  ["Write a short summary for the pull request.",
    "- Settings opens in about 600 ms instead of four seconds.\n\n- Provider files are read together, and usage totals are cached beside the log.\n\n- A truncated log is read again from the start."],
  ["Show me the loader as it is now.",
    "```ts\nexport async function loadSettings(dir: string) {\n  const [accounts, usage] = await Promise.all([\n    readAccounts(dir),\n    readUsage(dir),\n  ]);\n  return { accounts, usage };\n}\n```"],
  ["Leave it for now.",
    "Okay. Nothing else is open."],
];

const timestamp = (minute) => `2026-11-29T09:${String(minute).padStart(2, "0")}:00Z`;
const records = (turns) => turns.flatMap(([prompt, answer], index) => [
  {
    type: "user",
    timestamp: timestamp(index * 2),
    origin: { kind: "human" },
    message: { role: "user", content: prompt },
  },
  {
    type: "assistant",
    timestamp: timestamp(index * 2 + 1),
    message: { role: "assistant", content: [{ type: "text", text: answer }], stop_reason: "end_turn" },
  },
]);

const FEW = endedAgent(home, "qa-rhythm-few", "Speed up the settings page", "claude");
const MANY = endedAgent(home, "qa-rhythm-many", "Cache the usage totals", "claude");
for (const [agent, turns] of [[FEW, CONVERSATION.slice(0, 2)], [MANY, CONVERSATION]]) {
  const file = claudeTranscriptPath(home, agent);
  mkdirSync(path.dirname(file), { recursive: true, mode: 0o700 });
  writeFileSync(
    file,
    records(turns).map((record) => `${JSON.stringify({ ...record, sessionId: agent.conversationId })}\n`).join(""),
    { mode: 0o600 },
  );
}

writeFileSync(
  path.join(home, "conversation-rhythm-fixture.json"),
  JSON.stringify({ agents: [FEW, MANY], few: FEW.id, many: MANY.id, conversation: CONVERSATION }),
  { mode: 0o600 },
);
