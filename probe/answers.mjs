// A person writes to a real Claude Chat in Work: does the answer come, once, and is the message Read while it works? Throwaway (#4743).
import { randomUUID } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { loadBackendProfiles } from "../cli/lib/backend-profiles.mjs";
import { performBackendProfileRequest } from "../cli/lib/backend-transport.mjs";
import { PROVIDERS, caseContext, prepareCase, startAgent, stopCase, unpackedBundle, which } from "../scripts/qa/lib/bundle-case.mjs";
import { restrictQaUmask } from "../scripts/qa/lib/bundle-permissions.mjs";

restrictQaUmask();
const SPEC = { name: "answers", provider: "claude", runtime: "chat" };
const say = (what, value) => console.log(`## ${what}:`, typeof value === "string" ? value : JSON.stringify(value));
const agent = {
  marks: {}, limited: () => false, settle: () => {}, hold: () => Promise.resolve(),
  decide(conversation) {
    const last = conversation.at(-1);
    const asked = [...conversation].reverse().find((entry) => entry.from === "person" && /QUESTION-\w+/u.test(entry.text));
    const word = asked?.text.match(/QUESTION-(\w+)/gu)?.at(-1)?.slice(9);
    if (last?.from !== "tool" && word === "slow") return { step: { shell: { command: "sleep 12", background: false } } };
    return { step: { say: word ? `The answer to ${word}.` : "Noted." } };
  },
};
const out = path.resolve(process.env.DURE_QA_OUT); fs.mkdirSync(out, { recursive: true });
const context = caseContext(out, SPEC.name); context.agent = agent;
const ids = []; let failed = 0;
try {
  await prepareCase(SPEC, context, { out, bin: await unpackedBundle(process.argv[2], out), binaries: { claude: await which("claude", PROVIDERS.claude.variable) }, claudeChatRuntime: path.resolve(process.env.DURE_QA_CLAUDE_CHAT_RUNTIME) });
  const id = await startAgent(SPEC, context, "helper", null, "You are a quiet QA agent."); ids.push(id);
  const profile = loadBackendProfiles({ environment: context.environment }).profiles.find((entry) => entry.id === "local");
  const call = async (operation, body) => (await performBackendProfileRequest(profile, { operation, body: { schemaVersion: 1, ...body } }, { deadlineMs: 30_000 })).result;
  const team = async (command) => (await call("team.personal_command", { command })).reply;
  await call("team.personal_switch", { on: true });
  const { principal } = await team({ do: "register_agent", agent: id, managers: [] });
  const { id: dm } = await team({ do: "open_dm", with: principal });
  const page = async () => (await call("team.personal_query", { query: { read: "messages", conversation: dm, range: "latest", limit: 50 } })).answer.with;
  const until = async (seconds, look) => { const from = Date.now(); while (Date.now() - from < seconds * 1000) { const seen = look(await page()); if (seen) return { ms: Date.now() - from, seen }; await delay(500); } return null; };
  for (const word of ["one", "slow", "three"]) {
    await team({ do: "post", conversation: dm, body: `QUESTION-${word}: please answer.`, clientId: randomUUID() });
    if (word === "slow") {
      const read = await until(11, (now) => now.receipts?.at(-1)?.status === "read" && { receipts: now.receipts, progress: now.progress ?? null });
      if (!read) failed += 1;
      say(`${read ? "ok" : "WRONG"} the message is Read while Claude still works`, read ?? { shown: await page().then((now) => ({ receipts: now.receipts, progress: now.progress ?? null })) });
    }
    const got = await until(45, (now) => now.messages.some((message) => message.body.endsWith(`The answer to ${word}.`)));
    if (!got) failed += 1;
    say(`${got ? "ok" : "WRONG"} the answer to "${word}" is in Work`, got ?? "not in 45 s");
  }
  await delay(5000);
  const bodies = (await page()).messages.map((message) => message.body);
  say("the conversation", bodies);
  const want = ["You are a quiet QA agent.", "QUESTION-one: please answer.", "Noted.", "The answer to one.", "QUESTION-slow: please answer.", "The answer to slow.", "QUESTION-three: please answer.", "The answer to three."];
  const right = bodies.join("\n\n") === want.join("\n\n"); say("messages in one reply", bodies.includes("Noted.\n\nThe answer to one."));
  if (!right && !process.env.PACKAGE_ONLY) failed += 1; say(`${right ? "ok" : "WRONG"} every answer once and in order`, bodies.length);
  const { DatabaseSync } = await import("node:sqlite");
  const db = new DatabaseSync(path.join(context.home, ".dure/backend/application-state.sqlite3"), { readOnly: true });
  for (const row of db.prepare("SELECT sequence, turn_id, client_message_id, body_json, created_at_ms FROM agent_timeline_rows ORDER BY sequence").all()) {
    const body = JSON.parse(row.body_json); const text = JSON.stringify(body);
    say(`row ${row.sequence} ${new Date(Number(row.created_at_ms)).toISOString().slice(14, 23)} turn ${String(row.turn_id ?? "-").slice(-8)} message ${String(row.client_message_id ?? "-").slice(-8)}`, text.slice(0, 230));
  }
  db.close();
  const log = path.join(context.home, ".dure/backend/logs/backend.log");
  say("unreadable replies in the log", (fs.existsSync(log) ? fs.readFileSync(log, "utf8") : "").split("reply_unreadable").length - 1);
} catch (error) { failed += 1; say("WRONG it stopped", String(error?.stack ?? error).slice(0, 1500)); }
finally { await stopCase(context, ids).catch((error) => say("stopping", String(error).slice(0, 300))); }
say("result", failed ? `WRONG: ${failed}` : "all as it should be");
process.exit(failed ? 1 : 0);
