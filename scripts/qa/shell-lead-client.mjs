import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { withoutLocalGitOverrides } from "../lib/git-environment.mjs";
import { appWindowId, captureAppWindow } from "./lib/app-window-capture.mjs";
import { waitForQaLogReceipt } from "./lib/qa-log-receipt.mjs";

// A person opens a plain shell pane and types `dure run` into it, three
// times. The Runs record the shell's Hmux Session as their parent; the app
// must nest them under the shell in Spaces and in the Work view, and keep
// them there after the Session behind the pane is replaced twice by the
// app's own recovery of a lost Host.

const proof = process.env.DURE_QA_SHELL_LEAD_PROOF;
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
const stateRoot = process.env.DURE_QA_STATE_ROOT;
const home = process.env.HOME;
const channel = process.env.DURE_APP_CHANNEL;
assert.ok(proof && evidence && stateRoot && home && channel, "Run through shell-lead-smoke.sh");
assert.ok(home.startsWith(`${stateRoot}/`), "QA HOME must stay inside its state root");

const cliPath = resolve("cli/dure.mjs");
const environment = { ...process.env };
// The client is not a pane: only the shell it types into has a Session.
delete environment.HMUX_SESSION_ID;
delete environment.HMUX_WORKSPACE_ID;
const transcript = [];
function record(entry) {
  transcript.push(entry);
  writeFileSync(join(evidence, "shell-lead-transcript.json"), JSON.stringify(transcript, null, 2));
}
function cli(args) {
  const result = spawnSync(process.execPath, [cliPath, ...args], {
    cwd: home, env: environment, encoding: "utf8", timeout: 120_000, maxBuffer: 4 * 1024 * 1024,
  });
  if (result.error) throw result.error;
  record({ args, code: result.status, stdout: result.stdout.slice(0, 4000), stderr: result.stderr.slice(0, 2000) });
  assert.equal(result.status, 0, `${args.join(" ")}: ${result.stderr}\n${result.stdout}`);
  return result.stdout;
}
const json = (...args) => JSON.parse(cli([...args, "--json"]));

function receipt(phase, timeoutMs = 300_000) {
  return waitForQaLogReceipt(`shell-lead-${phase}`, proof, {
    timeoutMs, failedName: "shell-lead-failed",
  });
}

let windowId;
function capture(name) {
  windowId ??= appWindowId();
  captureAppWindow(windowId, join(evidence, name));
  return name;
}

// A cold worktree spends minutes in Vite dependency reloads before the probe runs.
await receipt("ready", 900_000);

const repo = join(home, "projects", "app");
mkdirSync(repo, { recursive: true });
const git = (...args) => execFileSync("git", args, { cwd: repo, env: withoutLocalGitOverrides(), encoding: "utf8" });
git("init", "--initial-branch=main");
git("-c", "user.name=QA", "-c", "user.email=qa@example.test", "commit", "--allow-empty", "-m", "Fixture");

const space = json("client", "space", "create", "--name", "Shell lead", "--select").space.spaceId;
json("client", "project", "add", repo, "--space-id", space, "--register-backend");
const pane = json("client", "pane", "create", "--space-id", space, "--cwd", repo).pane;
assert.equal(pane.spaceId, space);
writeFileSync(join(home, "shell-created.json"), JSON.stringify({ spaceId: space, panelId: pane.panelId }));
const shell = await receipt("shell", 180_000);
assert.deepEqual(shell.session, { sessionId: pane.sessionId, workspaceId: pane.workspaceId });

async function until(label, read, accept, timeoutMs = 60_000) {
  const deadline = Date.now() + timeoutMs;
  let last;
  for (;;) {
    last = read();
    if (accept(last)) return last;
    assert.ok(Date.now() < deadline, `${label}: ${JSON.stringify(last)?.slice(-2000)}`);
    await delay(500);
  }
}
const screen = () => cli(["read", pane.sessionId, "--workspace", pane.workspaceId, "-n", "200"]);
await until("terminal input", () => json("client", "pane", "state", pane.panelId), (value) => value.pane.actions.includes("terminal.input"));
let typed = 0;
function type(text) {
  typed += 1;
  const applied = json("client", "pane", "act", pane.panelId, "terminal.input", "--args-json",
    JSON.stringify({ text, appendEnter: true }), "--idempotency-key", `shell-lead-${proof}-${typed}`);
  assert.equal(applied.pane.result.outcome, "applied");
}

// What the shell itself knows: the Session Hmux gave it, and the app channel.
type(`env | grep -E '^(HMUX_SESSION_ID|HMUX_WORKSPACE_ID|DURE_APP_CHANNEL|DURE_HOME)=' | sort > ~/shell-env.txt; printf 'SHELL_%s\\n' ENV`);
await until("shell environment", screen, (value) => value.includes("SHELL_ENV"));
const shellEnv = Object.fromEntries(
  readFileSync(join(home, "shell-env.txt"), "utf8").trim().split("\n").map((line) => line.split(/=(.*)/s).slice(0, 2)),
);
assert.equal(shellEnv.HMUX_SESSION_ID, pane.sessionId, "the shell holds the pane's Hmux Session");
assert.equal(shellEnv.HMUX_WORKSPACE_ID, pane.workspaceId);

// The `dure` a person types: the CLI installed for this channel, if the runner
// installed one, else this checkout's. The QA channel is unique, so a shell
// that does not carry it is pointed at it; the evidence records which.
const installed = join(home, ".local/share/hebbian-ide-cli/channels", channel, "bin/dure");
const dure = existsSync(installed) ? `'${installed}'` : `'${process.execPath}' '${cliPath}'`;
const channelPrefix = shellEnv.DURE_APP_CHANNEL === channel ? "" : `DURE_APP_CHANNEL='${channel}' `;
const workers = ["login-fix", "search-index", "release-notes"];
writeFileSync(join(home, "worker-brief.txt"), "ok", { mode: 0o600 });
for (const name of workers) {
  type(`${channelPrefix}${dure} run --name ${name} --provider claude --runtime terminal --json --prompt-file ~/worker-brief.txt > ~/run-${name}.json 2> ~/run-${name}.err; printf 'RUN_%s_%s\\n' DONE ${name}`);
  await until(`dure run ${name}`, screen, (value) => value.includes(`RUN_DONE_${name}`), 240_000);
}
const runs = Object.fromEntries(workers.map((name) => {
  const text = readFileSync(join(home, `run-${name}.json`), "utf8");
  const error = readFileSync(join(home, `run-${name}.err`), "utf8");
  record({ run: name, stdout: text.slice(0, 6000), stderr: error.slice(0, 2000) });
  assert.ok(text.trim(), `dure run ${name} printed no receipt: ${error}`);
  return [name, JSON.parse(text)];
}));
const agentIds = workers.map((name) => runs[name].summary.agentId);
for (const name of workers) {
  const parent = runs[name].summary.parent;
  assert.equal(parent?.sessionId, pane.sessionId, `${name}: the Run records the shell's Session as its parent: ${JSON.stringify(parent)}`);
}
writeFileSync(join(home, "runs-started.json"), JSON.stringify({ spaceId: space, shellPanelId: pane.panelId, agentIds }));

const nested = await receipt("nested", 360_000);
let shellKey = Object.values(nested.managers)[0];
for (const id of agentIds) {
  assert.equal(nested.managers[id], shellKey, `${id} nests under the shell`);
  assert.deepEqual(nested.sources[id], ["run_parent_shell"]);
}
const node = nested.shells.find((entry) => entry.key === shellKey);
assert.deepEqual(node?.session, { sessionId: pane.sessionId, workspaceId: pane.workspaceId });
assert.deepEqual(node?.panes, [[space, pane.panelId]]);

// The Session behind the pane is replaced the way it most often is: its Host
// is lost, as in a reboot, and the dead shell is recovered as a fresh one in
// the same pane. The client stops the shell's Host by the process id this QA
// app's own Hmux reports for it, and only when no other Session shares that
// process. It then runs the pane's own rehost action, which runs the
// standalone recovery the app's automatic pass runs; that pass observes only
// a visible window, and this one stays in the background. It does so twice,
// so the shell must hold both Sessions its pane showed.
function shellHostPid(session) {
  const listed = json("ls");
  const rows = Array.isArray(listed) ? listed : listed.agents ?? listed.sessions ?? [];
  const hostPid = (entry) => entry?.runtime?.hostProcess?.pid;
  const row = rows.find((entry) => entry.sessionId === session.sessionId && entry.workspaceId === session.workspaceId);
  const pid = hostPid(row);
  assert.ok(Number.isInteger(pid) && pid > 1, `the shell's Host process: ${JSON.stringify(row)?.slice(0, 2000)}`);
  const sharing = rows.filter((entry) => entry !== row && hostPid(entry) === pid);
  assert.deepEqual(sharing.map((entry) => entry.sessionId), [], "the shell's Host serves no other Session");
  return pid;
}
function attempt(args) {
  const result = spawnSync(process.execPath, [cliPath, ...args, "--json"], {
    cwd: home, env: environment, encoding: "utf8", timeout: 120_000, maxBuffer: 4 * 1024 * 1024,
  });
  record({ args, code: result.status, stdout: result.stdout?.slice(0, 2000), stderr: result.stderr?.slice(0, 1000) });
  return result.status === 0 ? JSON.parse(result.stdout) : undefined;
}
async function loseHostAndRecover(session, step) {
  const pid = shellHostPid(session);
  record({ hostLoss: { session, pid } });
  process.kill(pid, "SIGKILL");
  // Until Hmux sees the Host gone, the live shell is not recoverable.
  const recovered = await until(`recovery ${step}`, () =>
    attempt(["client", "pane", "act", pane.panelId, "rehost", "--idempotency-key", `shell-lead-${proof}-recover-${step}-${Date.now()}`]),
  (value) => value?.pane?.invoked === "rehost", 120_000);
  assert.equal(recovered.pane.invoked, "rehost");
}
const replacements = [["first host loss", loseHostAndRecover], ["second host loss", loseHostAndRecover]];
const replacedSteps = [];
let shown = { sessionId: pane.sessionId, workspaceId: pane.workspaceId };
const replaced = [];
for (const [index, [label, replace]] of replacements.entries()) {
  const step = index + 1;
  await replace(shown, step);
  writeFileSync(join(home, `replaced-${step}`), "");
  const after = await receipt(`replaced-${step}`, 300_000);
  assert.notDeepEqual(after.session, shown, `${label} gives the pane a new Session`);
  replaced.push(shown);
  shown = after.session;
  const key = Object.values(after.managers)[0];
  assert.notEqual(key, shellKey, `${label}: the shell is keyed by its new Session`);
  for (const id of agentIds) {
    assert.equal(after.managers[id], key, `${label}: ${id} stays under the shell`);
    assert.deepEqual(after.sources[id], ["run_parent_shell"]);
  }
  const holder = after.shells.find((entry) => entry.key === key);
  assert.deepEqual(holder?.session, shown);
  assert.deepEqual(holder?.panes, [[space, pane.panelId]]);
  assert.deepEqual(
    after.pastSessions.filter((past) => past.holder === key).map((past) => past.session),
    replaced,
    `${label}: the shell holds every Session its pane showed`,
  );
  shellKey = key;
  replacedSteps.push({ label, ...after });
}

const results = { shellEnv, channelPrefixed: Boolean(channelPrefix), installedCli: existsSync(installed), nested, replacedSteps };
const images = [];
for (const theme of ["light", "dark"]) {
  const spaces = await receipt(`spaces-${theme}`);
  assert.equal(spaces.dark, theme === "dark", `spaces-${theme}: theme`);
  const shellRow = spaces.rows.findIndex((row) => row.key === pane.panelId);
  assert.ok(shellRow >= 0, "the shell has its Spaces row");
  const workerRows = agentIds.map((id) => spaces.rows.findIndex((row) => row.key === spaces.workerPanels[id]));
  for (const index of workerRows) {
    assert.ok(index > shellRow && spaces.rows[index].nested, "each worker sits in the shell's fold, below it");
  }
  assert.ok(spaces.folds.some((fold) => fold.label?.includes("3")), "the fold counts the three workers");
  results[`spaces-${theme}`] = spaces;
  images.push(capture(`spaces-${theme}.png`));
  writeFileSync(join(home, `captured-spaces-${theme}`), "");

  const work = await receipt(`work-${theme}`);
  assert.equal(work.dark, theme === "dark", `work-${theme}: theme`);
  assert.equal(work.selected, shellKey);
  // Needs you lists every agent that waits for a person, at any depth, with
  // its path; the project group's top level shows who stands where, and an
  // open lead's agents stand a level in.
  const grouped = work.rows.filter(
    (entry) => entry.section !== work.needsYouHeading && !entry.folded && entry.level === 0,
  );
  const listed = grouped.map((entry) => entry.key);
  assert.ok(listed.includes(shellKey), "Work lists the shell in its project");
  for (const id of agentIds) {
    assert.ok(!listed.includes(id), "at Top level the workers sit under the shell, not beside it");
    for (const entry of work.rows.filter((row) => row.key === id && row.section !== work.needsYouHeading)) {
      assert.ok(entry.level >= 1, `${id} stands a level in, under the shell`);
    }
  }
  const row = grouped.find((entry) => entry.key === shellKey);
  assert.ok(row.tone, "the shell's row carries a mark");
  assert.match(row.text, /3/, "the shell's row sums up the three agents it manages");
  assert.ok(work.detail.tone, "the shell's card carries a mark");
  assert.deepEqual([...work.detail.managed].sort(), [...agentIds].sort(), "the shell's detail lists its agents");
  results[`work-${theme}`] = work;
  images.push(capture(`work-${theme}.png`));
  writeFileSync(join(home, `captured-work-${theme}`), "");
}

await receipt("done");
writeFileSync(join(evidence, "shell-lead.json"), JSON.stringify({ result: "passed", results, images }, null, 2));
console.log("PASS: dure run typed into a plain shell pane nests its Runs under the shell in Spaces and Work, across two automatic Host-loss recoveries", images);
