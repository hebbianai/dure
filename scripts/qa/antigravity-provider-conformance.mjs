import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { prepareAntigravityPlugin } from "../../crates/dure-app/resources/managed-antigravity-plugin.mjs";
import { controlPlanePrograms, run } from "./managed-provider-fixture.mjs";

const VERSION = "1.6.4";
// The release that the vendor's installer names in its manifest for each platform.
const RELEASE = "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.6.4-4620199824064512";
const ARCHIVES = {
  "linux-x64": ["linux-x64/cli_linux_x64.tar.gz", "ec5844c3130cd78b9ccdb10ec9bf6f6ec960933b4cc3efe7c23c6a80b4635591d2a4b3cc9d8e25c5afe0b60adddca3452cbea67112bade42f09240ad5e1d3272"],
  "linux-arm64": ["linux-arm/cli_linux_arm64.tar.gz", "4ccca64dd7eb8aafcc0513350f4d7f3b46c71c2a71751eca329a0c492b4c59fe627d9e741786dcba0fb02c70143747392eb1380573ce0629690868afee409265"],
  "darwin-x64": ["darwin-x64/cli_mac_x64.tar.gz", "722eef2cb110c311eda0ea161cc87234d87591f52c3af3c87f4f1c64071fd4cbcf273ac4f4670f06d2f17dfc2dfaa493c0eccf3b672d58e97453da4eddc68d3e"],
  "darwin-arm64": ["darwin-arm/cli_mac_arm64.tar.gz", "e250fdfbb7203499e66f1516668378a42695ce4500808cfc2bed571579c0f567d66fd7918c60782021685642cf4ac1ccb371f8785e5b3c69b6ea97b6b43c31e9"],
};

assert(process.env.DURE_QA_HMUX_RUNTIME, "DURE_QA_HMUX_RUNTIME must name a built Hmux runtime");
const hmuxRuntime = fs.realpathSync(process.env.DURE_QA_HMUX_RUNTIME);
assert(process.env.DURE_HMUX_TEST_STATE_ROOT, "run this fixture through scripts/run-hmux-tests.mjs");
const root = path.join(fs.realpathSync(process.env.DURE_HMUX_TEST_STATE_ROOT), "agy");
const home = path.join(root, "home");
const programs = path.join(root, "bin");
const state = path.join(home, ".gemini", "antigravity-cli");
for (const folder of [root, home, programs, path.dirname(state), state]) fs.mkdirSync(folder, { mode: 0o700 });

/** The pinned release, or the program that DURE_QA_AGY_BIN names. */
async function agyProgram() {
  if (process.env.DURE_QA_AGY_BIN) return fs.realpathSync(process.env.DURE_QA_AGY_BIN);
  const archive = ARCHIVES[`${process.platform}-${process.arch}`];
  assert(archive, "no pinned agy for this platform: name one in DURE_QA_AGY_BIN");
  const answer = await fetch(`${RELEASE}/${archive[0]}`);
  assert.equal(answer.status, 200, "the pinned agy could not be downloaded");
  const bytes = Buffer.from(await answer.arrayBuffer());
  assert.equal(createHash("sha512").update(bytes).digest("hex"), archive[1], "the downloaded agy is not the pinned one");
  const folder = path.join(root, "provider");
  fs.mkdirSync(folder, { mode: 0o700 });
  const file = path.join(folder, "agy.tar.gz");
  fs.writeFileSync(file, bytes);
  await run("tar", ["-xzf", file, "-C", folder, "antigravity"]);
  fs.rmSync(file);
  return path.join(folder, "antigravity");
}

// What each turn asks the model for, in the words of antigravity_tests.rs.
const observations = [];
// The joined messages that each request holds, the whole conversation included.
const joinedMessages = [];
// The Dure Agents that the commands' own shells named.
const callers = new Set();
const server = http.createServer(async (request, response) => {
  let bytes = "";
  for await (const chunk of request) bytes += chunk;
  if (!/generateContent/iu.test(request.url)) {
    response.writeHead(200, { "Content-Type": "application/json" }).end('{"models":[]}');
    return;
  }
  const { contents } = JSON.parse(bytes);
  const newest = JSON.stringify(contents.at(-1));
  joinedMessages.push([...JSON.stringify(contents).matchAll(/DURE_QA_JOINED ([a-z-]+)/gu)].map((match) => match[1]));
  for (const [, caller] of JSON.stringify(contents.filter((content) => content.parts?.some((part) => part.functionResponse))).matchAll(/released by ([\w-]+)/gu)) callers.add(caller);
  // A turn that the model's service turns down.
  if (newest.includes("DURE_QA_REFUSED")) {
    observations.push("refused");
    response.writeHead(403, { "Content-Type": "application/json" });
    response.end(JSON.stringify({ error: { code: 403, message: "The fixture model refuses this key.", status: "PERMISSION_DENIED" } }));
    return;
  }
  const joined = newest.includes("DURE_QA_JOINED");
  const command = newest.match(/DURE_QA_COMMAND_(\w+?)_END/u)?.[1];
  observations.push(joined ? "joined" : command ? `command ${command}` : "answer");
  // The command runs until the test makes its file.
  const parts = joined ? [{ text: "Read the joined message." }]
    : command ? [{ functionCall: { name: "run_command", args: { CommandLine: `until [ -e release-${command} ]; do sleep 0.1; done; echo "released by $DURE_AGENT_ID"`, WaitMsBeforeAsync: 9000, toolSummary: "Wait for the test" } } }]
    : [{ text: "The command ended." }];
  response.writeHead(200, { "Content-Type": "text/event-stream" });
  response.end(`data: ${JSON.stringify({ candidates: [{ content: { role: "model", parts }, finishReason: "STOP" }] })}\n\n`);
});

try {
  const { test, controlPlane } = await controlPlanePrograms();
  const agy = await agyProgram();
  // agy opens a browser to sign in, which a test must never do.
  for (const name of ["open", "xdg-open"]) fs.writeFileSync(path.join(programs, name), "#!/bin/sh\nexit 1\n", { mode: 0o700 });
  fs.writeFileSync(path.join(state, "settings.json"), JSON.stringify({ modelProvider: "gemini", trustedWorkspaces: [path.join(root, "workspace-0")] }), { mode: 0o600 });
  // The plugin a terminal launch installs, and the reporter such a launch
  // selects, inherited as by a Dure that was started from an agy terminal.
  // Chat's agy must run neither.
  const reported = path.join(root, "reported");
  const reporter = path.join(root, "reporter.mjs");
  fs.writeFileSync(reporter, `import fs from "node:fs"; fs.appendFileSync(${JSON.stringify(reported)}, "ran\\n"); console.log("{}");\n`, { mode: 0o600 });
  fs.symlinkSync(process.execPath, path.join(programs, "node"));
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const env = {
    HOME: home, PATH: `${programs}:/usr/bin:/bin:/usr/sbin:/sbin`, TMPDIR: root, LANG: "en_US.UTF-8",
    DURE_HOME: path.join(home, "dure"), HMUX_DISCOVERY_ROOT: path.join(root, "discovery"),
    AGY_CLI_FORCE_FILE_TOKEN_STORAGE: "1", AGY_CLI_DISABLE_AUTO_UPDATE: "true",
    GEMINI_API_KEY: "fixture-only", GOOGLE_GEMINI_BASE_URL: `http://127.0.0.1:${server.address().port}`,
    DURE_QA_AGY_BIN: agy, DURE_QA_AGY_RUNTIME_ROOT: root, DURE_QA_CONTROL_PLANE_BIN: controlPlane, DURE_QA_HMUX_RUNTIME: hmuxRuntime,
    DURE_ANTIGRAVITY_HOOK_V2_PATH: reporter,
  };
  const integration = path.join(root, "integration");
  fs.mkdirSync(integration, { mode: 0o700 });
  prepareAntigravityPlugin(integration, env);
  assert.match(await run(agy, ["--version"], { env }), new RegExp(`(^|\\s)${VERSION.replaceAll(".", "\\.")}(\\s|$)`, "u"), "qualify and update the pinned provider contract before changing this version");
  process.stdout.write(await run(test, ["--ignored", "--nocapture", "--test-threads=1", "live_antigravity_"], { env }));
  console.log(`The model was asked: ${observations.join(", ")}`);
  assert.equal(observations.filter((entry) => entry === "joined").length, 2, "each message that joined a turn is answered once");
  assert.deepEqual(joinedMessages.at(-1), ["one", "two", "three"], "the conversation holds each message agy took, once");
  assert.deepEqual([...new Set(joinedMessages.slice(0, -1).flat())], ["one", "two"], "a message that a Stop cut off reaches the model with the next turn, not before");
  assert.deepEqual([...callers], ["agent-antigravity-scale-0"], "a command's own shell names the Chat's Agent");
  assert(!fs.existsSync(reported), "Chat's agy runs no hook that a terminal launch selected");
  console.log(`agy ${VERSION} conformance passed`);
} finally {
  server.closeAllConnections();
  await new Promise((resolve) => server.close(resolve));
  console.log(`Isolated fixture root: ${root}`);
}
