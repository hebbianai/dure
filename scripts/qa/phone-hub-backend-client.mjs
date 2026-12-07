// Native QA for #1246 (sh scripts/qa/phone-hub-backend-smoke.sh): the phone
// connection of an installed app moves to the backend and goes on without the
// app. The app, its backend, Hmux and the relay protocol are real. The phone is
// `qa-phone`, paired the way an earlier version left it in app data.
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync, readlinkSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";
import path from "node:path";

const required = (name) => {
  const value = process.env[name]?.trim();
  if (!value) throw new Error(`${name} is required`);
  return value;
};
const home = required("HOME");
const dureHome = required("DURE_HOME");
const qaPhone = required("DURE_QA_PHONE");
const evidence = process.env.DURE_QA_EVIDENCE_DIR?.trim();
const appData = path.join(required("XDG_DATA_HOME"), "io.hebbian.ade");
const dure = path.join(home, ".local/share/hebbian-ide-cli/current/bin/dure");
const project = path.join(home, "phone-project");
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const steps = [];
const note = (step, detail = {}) => {
  steps.push({ step, ...detail });
  process.stdout.write(`${JSON.stringify({ step, ...detail })}\n`);
};
const check = (held, message) => {
  if (!held) throw new Error(message);
};
async function waitFor(description, predicate, timeoutMs = 120_000) {
  const deadline = Date.now() + timeoutMs;
  let lastError;
  while (Date.now() < deadline) {
    try {
      const value = await predicate();
      if (value) return value;
    } catch (error) { lastError = error; }
    await sleep(500);
  }
  throw new Error(`timed out waiting for ${description}${lastError ? `: ${String(lastError).slice(0, 600)}` : ""}`);
}
const screenshot = (name) => {
  if (evidence) spawnSync("import", ["-window", "root", path.join(evidence, `${name}.png`)]);
};
const cli = (...args) => JSON.parse(execFileSync(dure, [...args, "--json"], { cwd: home, encoding: "utf8", timeout: 120_000 }));

// The app, as the runner started it: the same executable and environment,
// without what only this client was given.
let appPid = Number(required("DURE_QA_APP_PID"));
const appExecutable = readlinkSync(`/proc/${appPid}/exe`);
const appEnvironment = Object.fromEntries(Object.entries(process.env)
  .filter(([name]) => !name.startsWith("DURE_QA_") && name !== "DURE_HMUX_RUNTIME_BIN"));
async function quitApp() {
  const closed = spawnSync("wmctrl", ["-c", "Dure"], { encoding: "utf8" });
  check(closed.status === 0, `could not close the app's window: ${closed.stderr}`);
  await waitFor("the app to quit", () => {
    try { return /\) Z /.test(readFileSync(`/proc/${appPid}/stat`, "utf8")); } catch { return true; }
  });
}
async function startApp() {
  const app = spawn(appExecutable, [], {
    detached: true,
    env: { ...appEnvironment, WEBKIT_DISABLE_DMABUF_RENDERER: "1" },
    stdio: ["ignore", "ignore", "inherit"],
  });
  app.unref();
  appPid = app.pid;
  await waitFor("the app's window", () =>
    spawnSync("xdotool", ["search", "--onlyvisible", "--name", "^Dure$"], { encoding: "utf8" }).stdout.trim());
}
// This run's backend, by its executable's name and this run's home.
const backends = () => readdirSync("/proc").filter((name) => /^\d+$/.test(name)).filter((pid) => {
  try {
    const command = readFileSync(`/proc/${pid}/cmdline`, "utf8").split("\0");
    return path.basename(command[0]) === "dure-control-plane" && command[1] === "serve"
      && readFileSync(`/proc/${pid}/environ`, "utf8").split("\0").includes(`DURE_HOME=${dureHome}`);
  } catch { return false; }
}).map(Number);

const relay = spawn(qaPhone, ["relay"], { stdio: ["ignore", "pipe", "inherit"] });
const relayEndpoint = await new Promise((resolve, reject) => {
  createInterface({ input: relay.stdout }).once("line", resolve);
  relay.once("error", reject);
});
let phone;
const ask = (request) => {
  const started = Date.now();
  const answer = JSON.parse(execFileSync(qaPhone, ["ask", phone, JSON.stringify(request)], { encoding: "utf8", timeout: 40_000 }));
  return { answer, ms: Date.now() - started };
};
const catalog = () => ask({ kind: "catalog" }).answer;
// The row of the agent the script named, with the seat the phone draws it in.
const listed = (session) => {
  const now = catalog();
  const row = now.sessions.find((entry) => entry.session_id === session);
  const seat = now.layout?.placements?.[session];
  return row && seat && { lifecycle: row.lifecycle, desktop: seat.desktop, project: seat.project };
};
const changes = (session) => ask({ kind: "git_status", session_id: session });
// Only the app's main window knows a session's folder.
const screenAnswers = (session) => waitFor("the app to answer the phone", () => {
  const { answer, ms } = changes(session);
  return answer.read && answer.files.some((file) => file.path === "changed.txt") && { files: answer.files.length, ms };
});
const run = (name, ...options) => {
  const started = cli("run", "--project", "phone", "--name", name, "--runtime", "terminal", ...options, "ok");
  check(started.summary?.sessionId, `dure run named no session: ${JSON.stringify(started).slice(0, 800)}`);
  return started.summary.sessionId;
};

try {
  // An earlier version hosted the hub in the app and paired this phone.
  await quitApp();
  mkdirSync(appData, { recursive: true });
  check(!existsSync(path.join(dureHome, "phone-hub")), "a first start made a phone identity");
  phone = execFileSync(qaPhone, ["pair", appData, relayEndpoint, "127.0.0.1"], { encoding: "utf8" }).trim();
  const serverId = JSON.parse(phone).serverId;
  note("paired-by-an-earlier-version", { appFiles: readdirSync(appData).filter((name) => name.startsWith("hub-")) });

  // The update: the app hands the identity over, and the phone keeps working.
  const updated = Date.now();
  await startApp();
  await waitFor("the phone's first answer after the update", () => catalog().hub_catalog_version);
  note("phone-answered-after-the-update", { ms: Date.now() - updated });
  const moved = readdirSync(appData).filter((name) => name.startsWith("hub-")).sort();
  check(existsSync(path.join(appData, "hub-in-backend")), `the app did not note the move: ${moved}`);
  check(!existsSync(path.join(appData, "hub-certificate.der")), `the app kept its identity: ${moved}`);
  const homeFiles = readdirSync(path.join(dureHome, "phone-hub")).sort();
  check(readFileSync(path.join(dureHome, "phone-hub/hub-server-id"), "utf8") === serverId, "the backend has another identity");
  note("moved", { appFiles: moved, backendFiles: homeFiles });

  // With the app open, an agent in its sidebar, and a question only the app's
  // window can answer.
  mkdirSync(project, { recursive: true, mode: 0o755 });
  const git = (...args) => execFileSync("git", ["-c", "user.name=QA", "-c", "user.email=qa@example.invalid", ...args], { cwd: project });
  git("init", "-q", "-b", "main");
  writeFileSync(path.join(project, "changed.txt"), "before\n");
  git("add", "changed.txt");
  git("commit", "-q", "-m", "QA project");
  writeFileSync(path.join(project, "changed.txt"), "after\n");
  writeFileSync(path.join(home, ".claude.json"), JSON.stringify({ projects: { [project]: { hasTrustDialogAccepted: true } } }), { mode: 0o600 });
  // A busy machine can miss the CLI's 2.5 s deadline. Asking again registers
  // the same project.
  await waitFor("the project to be registered", () => {
    try { return cli("projects", "register", "phone", "--path", project); } catch (error) {
      if (!String(error.stdout).includes("backend_transport_timeout")) throw error;
      note("registered-again-after-a-timeout");
      return false;
    }
  });
  const space = cli("client", "space", "create", "--name", "Phone QA", "--select").space.spaceId;
  const open = run("started-open", "--space", space);
  note("listed-with-the-app-open", await waitFor("the phone to list the agent", () => listed(open)));
  note("screen-answered", await screenAnswers(open));
  screenshot("app-open");

  // The app quits. The phone goes on, and what needs the app says so at once.
  await quitApp();
  note("listed-with-the-app-closed", await waitFor("the phone to list the agent without the app", () => listed(open), 20_000));
  const unanswered = changes(open);
  check(!unanswered.answer.read && unanswered.ms < 5_000, `unexpected answer without the app: ${JSON.stringify(unanswered)}`);
  note("screen-unreachable-at-once", { code: unanswered.answer.code, ms: unanswered.ms });
  // Only the app knows which account it has selected, so this names one.
  const closed = run("started-closed", "--account", "default");
  note("started-while-closed", await waitFor("the phone to list the agent started without the app", () => listed(closed), 30_000));

  // The app opens again and is the screen again.
  await startApp();
  note("screen-answered-after-reopening", await screenAnswers(open));
  screenshot("app-reopened");

  // The backend goes away while the app runs. The app starts it again, the
  // phone finds it, and the app attaches to the new one.
  const before = backends();
  check(before.length === 1, `expected one backend: ${before}`);
  const replaced = Date.now();
  process.kill(before[0], "SIGTERM");
  await waitFor("another backend", () => backends().some((pid) => pid !== before[0]));
  await waitFor("the phone to reach the new backend", () => listed(closed));
  note("backend-replaced", { phoneAnsweredMs: Date.now() - replaced });
  note("screen-answered-after-the-backend-changed", await screenAnswers(open));
  if (evidence) writeFileSync(path.join(evidence, "phone-hub-backend.json"), `${JSON.stringify(steps, null, 2)}\n`);
} finally {
  relay.kill();
}
