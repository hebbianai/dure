import assert from "node:assert/strict";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { controlPlanePrograms, providerProgram, run } from "./managed-provider-fixture.mjs";

const VERSION = "1.18.29";

assert(process.env.DURE_QA_HMUX_RUNTIME, "DURE_QA_HMUX_RUNTIME must name a built Hmux runtime");
const hmuxRuntime = fs.realpathSync(process.env.DURE_QA_HMUX_RUNTIME);
assert(process.env.DURE_HMUX_TEST_STATE_ROOT, "run this fixture through scripts/run-hmux-tests.mjs");
const root = path.join(fs.realpathSync(process.env.DURE_HMUX_TEST_STATE_ROOT), "oc");
fs.mkdirSync(root, { mode: 0o700 });
const home = path.join(root, "home");
fs.mkdirSync(home, { mode: 0o700 });
const observations = [];
let toolSequence = 0;
let largeReads = 0;
let releaseOfflineTurn;
const offlineTurnReleased = new Promise((resolve) => { releaseOfflineTurn = resolve; });

// Main requests per prompt that the model refuses, so OpenCode ends its turn
// or recovers from it (opencode_tests.rs reads how each turn ends in Chat).
const refusals = new Map();
/** The refusal of this request, if the newest prompt asks for one. */
function refusal(user) {
  const marker = user.match(/DURE_QA_(REFUSED|RETRIED|OVERFLOW)/u)?.[1];
  if (!marker) return undefined;
  const count = (refusals.get(marker) ?? 0) + 1;
  refusals.set(marker, count);
  if (marker === "REFUSED") return { status: 401, message: "The fixture key is invalid.", code: "invalid_api_key" };
  if (count > 1) return undefined;
  return marker === "RETRIED" ? { status: 503, message: "The fixture model is overloaded.", code: "server_error" }
    : { status: 400, message: "This model's maximum context length is 8192 tokens. However, your messages resulted in 9000 tokens.", code: "context_length_exceeded" };
}

const server = http.createServer(async (request, response) => {
  if (request.url === "/fixture/release-offline-turn") {
    releaseOfflineTurn();
    response.writeHead(204).end();
    return;
  }
  let bytes = "";
  for await (const chunk of request) bytes += chunk;
  const body = JSON.parse(bytes);
  const mainTurn = body.tools?.some((tool) => tool.function?.name === "bash") === true;
  const users = body.messages?.filter((message) => message.role === "user") ?? [];
  const user = JSON.stringify(users.at(-1)?.content ?? "");
  const afterTool = body.messages?.at(-1)?.role === "tool";
  const needsPermission = mainTurn && user.includes("DURE_QA_PERMISSION") && !afterTool;
  // The newest prompt that asks for the large read (opencode_tests.rs
  // LARGE_READ_BYTES), until OpenCode answers the read after it. OpenCode
  // sends the file it read back in a message after the tool result.
  const largeReadPrompt = body.messages?.findLastIndex((message) => message.role === "user" && JSON.stringify(message.content ?? "").includes("DURE_QA_LARGE_READ")) ?? -1;
  const largeRead = mainTurn && largeReadPrompt !== -1 && !body.messages.slice(largeReadPrompt).some((message) => message.role === "tool");
  const refused = mainTurn ? refusal(user) : undefined;
  observations.push({ model: body.model, effort: body.reasoning_effort, mainTurn, needsPermission, largeRead, refused: refused?.status });
  if (refused) {
    response.writeHead(refused.status, { "Content-Type": "application/json" });
    response.end(JSON.stringify({ error: { message: refused.message, type: refused.code, code: refused.code } }));
    return;
  }
  // This turn runs until Chat stops it.
  if (mainTurn && user.includes("DURE_QA_STOPPED")) return;
  // The fourth tool turn cannot ask for approval until the first control
  // plane is gone. This proves the process owns policy without a timing guess.
  if (needsPermission && toolSequence === 3) await offlineTurnReleased;
  const delta = needsPermission ? {
    role: "assistant", tool_calls: [{ index: 0, id: `fixture-tool-${++toolSequence}`, type: "function", function: {
      name: "bash", arguments: JSON.stringify({ command: "printf dure-opencode-fixture", description: "Read the isolated fixture marker" }),
    } }],
  } : largeRead ? {
    role: "assistant", tool_calls: [{ index: 0, id: `fixture-large-read-${++largeReads}`, type: "function", function: {
      name: "read", arguments: JSON.stringify({ filePath: "large-read.pdf" }),
    } }],
  } : { role: "assistant", content: "Dure OpenCode fixture answer." };
  response.writeHead(200, { "Content-Type": "text/event-stream" });
  for (const chunk of [
    { id: "fixture-answer", object: "chat.completion.chunk", created: 1, model: body.model, choices: [{ index: 0, delta, finish_reason: null }] },
    { id: "fixture-answer", object: "chat.completion.chunk", created: 1, model: body.model, choices: [{ index: 0, delta: {}, finish_reason: needsPermission || largeRead ? "tool_calls" : "stop" }], usage: { prompt_tokens: 10, completion_tokens: 6, total_tokens: 16 } },
  ]) response.write(`data: ${JSON.stringify(chunk)}\n\n`);
  response.end("data: [DONE]\n\n");
});

try {
  const { test, controlPlane } = await controlPlanePrograms();
  // The npm package `opencode-ai` only starts this one, the program itself.
  const native = `opencode-${process.platform}-${process.arch}`;
  const opencode = await providerProgram("DURE_QA_OPENCODE_BIN", { release: `${native}@${VERSION}`, program: `${native}/bin/opencode`, root });
  // The model list is read from the `opencode` on PATH, whatever the file's own name.
  const programs = path.join(root, "bin");
  fs.mkdirSync(programs, { mode: 0o700 });
  fs.symlinkSync(opencode, path.join(programs, "opencode"));
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const model = { name: "Fixture model", reasoning: true, variants: { low: { reasoningEffort: "low" }, high: { reasoningEffort: "high" } }, limit: { context: 8192, output: 1024 } };
  const env = {
    HOME: home, PATH: `${programs}:/usr/bin:/bin:/usr/sbin:/sbin`, TMPDIR: root, LANG: "en_US.UTF-8",
    XDG_CONFIG_HOME: path.join(home, ".config"), XDG_DATA_HOME: path.join(home, ".local/share"), XDG_CACHE_HOME: path.join(home, ".cache"), XDG_STATE_HOME: path.join(home, ".local/state"),
    DURE_HOME: path.join(home, "dure"), HMUX_DISCOVERY_ROOT: path.join(root, "discovery"),
    OPENCODE_DISABLE_AUTOUPDATE: "1", OPENCODE_DISABLE_DEFAULT_PLUGINS: "1", OPENCODE_DISABLE_PROJECT_CONFIG: "1",
    OPENCODE_CONFIG_CONTENT: JSON.stringify({
      enabled_providers: ["fixture"], permission: { bash: "ask", edit: "ask" },
      provider: { fixture: { npm: "@ai-sdk/openai-compatible", name: "Fixture", options: { baseURL: `http://127.0.0.1:${server.address().port}/v1`, apiKey: "fixture-only" }, models: { "fixture-model": model, "fixture-alternate": { ...model, name: "Fixture alternate" } } } }, model: "fixture/fixture-model",
    }),
    DURE_QA_OPENCODE_OFFLINE_RELEASE: `http://127.0.0.1:${server.address().port}/fixture/release-offline-turn`,
    DURE_QA_OPENCODE_BIN: opencode, DURE_QA_CONTROL_PLANE_BIN: controlPlane, DURE_QA_HMUX_RUNTIME: hmuxRuntime, DURE_QA_OPENCODE_RUNTIME_ROOT: root,
  };
  assert.equal((await run(opencode, ["--version"], { env })).trim(), VERSION, "qualify and update the pinned provider contract before changing this version");
  process.stdout.write(await run(test, ["--ignored", "--nocapture", "--test-threads=1", "live_opencode_"], { env }));
  const actual = observations.filter((entry) => entry.mainTurn);
  // Only Chat asks for the permission, after each switch of its settings and once offline.
  assert.deepEqual(actual.filter((entry) => entry.needsPermission).map((entry) => `${entry.model}/${entry.effort}`),
    ["fixture-model/low", "fixture-alternate/low", "fixture-alternate/high", "fixture-alternate/high"], "each Chat turn uses the settings it was switched to");
  assert.equal(actual.filter((entry) => entry.largeRead).length, 2, "OpenCode reads the large PDF once in the Terminal and once in Chat");
  assert.deepEqual(actual.map((entry) => entry.refused).filter(Boolean), [401, 503, 400], "OpenCode asks again only for a request it retries");
  const evidence = process.env.DURE_QA_OPENCODE_EVIDENCE ?? `/tmp/dure-opencode-conformance-${process.pid}.json`;
  fs.writeFileSync(evidence, JSON.stringify({ version: VERSION, observations }, null, 2), { mode: 0o600 });
  console.log(`OpenCode ${VERSION} conformance passed; evidence: ${evidence}`);
} finally {
  server.closeAllConnections();
  await new Promise((resolve) => server.close(resolve));
  console.log(`Isolated fixture root: ${root}`);
}
