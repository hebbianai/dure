import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { once } from "node:events";
import { readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { replyClaudeMessage } from "./lib/claude-messages-reply.mjs";
import { waitForQaLogReceipt } from "./lib/qa-log-receipt.mjs";

// A real Claude Code agent, started the way `dure run` starts one, must get
// its brief as its first turn while no process line carries the brief, so a
// `pkill -f` naming text from it cannot stop the agent (#865).

const proof = process.env.DURE_QA_CLAUDE_FIRST_PROMPT_PROOF;
const marker = process.env.DURE_QA_CLAUDE_FIRST_PROMPT_MARKER;
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
const stateRoot = process.env.DURE_QA_STATE_ROOT;
const home = process.env.HOME;
const port = Number(process.env.DURE_QA_CLAUDE_FIRST_PROMPT_API_PORT);
assert.ok(proof && marker && evidence && stateRoot && home && port, "Run through claude-first-prompt-smoke.sh");
assert.ok(home.startsWith(`${stateRoot}/`), "QA HOME must stay inside its state root");
const { brief } = JSON.parse(readFileSync(join(home, "claude-first-prompt-fixture.json"), "utf8"));

const firstTurns = [];
const errors = [];
let replies = 0;

function userTexts(message) {
  if (message?.role !== "user") return [];
  if (typeof message.content === "string") return [message.content];
  return message.content.filter((block) => block.type === "text").map((block) => block.text);
}

const server = createServer((request, response) => {
  let raw = "";
  request.on("data", (bytes) => { raw += bytes; if (raw.length > 8 * 1024 * 1024) request.destroy(); });
  request.on("end", () => {
    try {
      if (request.url?.startsWith("/v1/messages/count_tokens")) {
        response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({ input_tokens: 1 }));
        return;
      }
      if (!request.url?.startsWith("/v1/messages")) { response.writeHead(200).end("{}"); return; }
      assert.equal(request.headers["x-api-key"], "qa-no-real-provider-access");
      const body = JSON.parse(raw);
      // The main conversation offers tools; title and topic requests do not.
      if (body.tools?.length) {
        firstTurns.push({ at: Date.now(), texts: userTexts(body.messages?.[0]) });
      }
      const id = `msg_fixture_${++replies}`;
      const content = [{ type: "text", text: "Release check noted." }];
      if (body.stream) {
        replyClaudeMessage(response, body.model, content, "end_turn", id);
      } else {
        response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({
          id, type: "message", role: "assistant", model: body.model, content,
          stop_reason: "end_turn", stop_sequence: null, usage: { input_tokens: 1, output_tokens: 1 },
        }));
      }
    } catch (error) {
      errors.push(error.message);
      response.writeHead(500).end("{}");
    }
  });
});
server.listen(port, "127.0.0.1");
await once(server, "listening");
writeFileSync(join(home, "claude-first-prompt-api-ready"), "");

/** Every process line that names the brief's marker, the full argument
 * list `pgrep -f` and `pkill -f` match, and the Claude processes this run
 * started. */
const argvHits = new Set();
const providerLines = new Set();
function sample() {
  const listing = spawnSync("ps", ["-axww", "-o", "pid=,command="], { encoding: "utf8" }).stdout;
  for (const line of listing.split("\n")) {
    const command = line.trim().replace(/^\d+\s+/, "");
    if (command.includes(marker)) argvHits.add(command);
    const executable = command.split(" ", 1)[0];
    if ((executable === "claude" || executable.endsWith("/claude")) && command.includes(stateRoot)) {
      providerLines.add(command);
    }
  }
}

function receipt(phase, timeoutMs = 240_000) {
  return waitForQaLogReceipt(`claude-first-prompt-${phase}`, proof, {
    timeoutMs, failedName: "claude-first-prompt-failed",
  });
}

let sampler;
try {
  // A cold worktree spends minutes in Vite dependency reloads before the probe runs.
  await receipt("spawning", 600_000);
  sampler = setInterval(sample, 100);
  const spawned = await receipt("spawned", 120_000);
  const done = await receipt("done", 120_000);
  clearInterval(sampler);
  sample();

  const failures = [...errors];
  const first = firstTurns[0];
  if (!first) failures.push("Claude never asked the API for its first turn");
  else if (!first.texts.some((text) => text.includes(brief))) {
    failures.push(`Claude's first turn did not carry the brief: ${JSON.stringify(first.texts)}`);
  }
  if (argvHits.size) failures.push(`The brief was on a command line: ${[...argvHits].join(" | ")}`);
  if (!providerLines.size) failures.push("No Claude process of this run was seen while sampling");
  const report = {
    result: failures.length === 0 ? "passed" : "failed",
    failures,
    spawned,
    done,
    firstTurnMsAfterSpawnCall: first ? first.at - spawned.calledAt : null,
    firstTurnTexts: first?.texts ?? [],
    argvHits: [...argvHits],
    providerLines: [...providerLines],
  };
  writeFileSync(join(evidence, "claude-first-prompt.json"), JSON.stringify(report, null, 2));
  assert.deepEqual(failures, [], JSON.stringify(failures));
  console.log("PASS: Claude took its brief as its first turn and no process line carried it", {
    firstTurnMsAfterSpawnCall: report.firstTurnMsAfterSpawnCall,
    providerLines: report.providerLines,
  });
} finally {
  clearInterval(sampler);
  server.close();
  server.closeAllConnections();
}
