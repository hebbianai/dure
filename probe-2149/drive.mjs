// Runs the published Dure app in disposable homes on a disposable Mac and uses
// a Host's Ports and its localhost links as a person does (#2149): real clicks
// and keys, a real Linux SSH Host, and HTTP requests from this Mac as the
// evidence. Each check records what it saw; a failed one leaves a screenshot
// and the window's named elements, and the next still runs.
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, openSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const work = process.argv[2];
const parts = (process.argv[3] || "ports,restart,links,cli").split(",");
const shots = join(work, "shots");
const gui = join(work, "gui");
const host = join(work, "host");
const onMac = process.platform === "darwin";
// Hmux's sockets live under these roots, and macOS caps a socket's path.
const root = realpathSync(mkdtempSync("/tmp/d2149."));
// What the desktop gives the app on Linux; macOS needs none of it.
const session = Object.fromEntries(["DISPLAY", "XAUTHORITY", "DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR"]
  .filter((name) => process.env[name]).map((name) => [name, process.env[name]]));
const env = {
  HOME: join(root, "home"), DURE_HOME: join(root, "dure"), HMUX_DISCOVERY_ROOT: join(root, "hmux"),
  TMPDIR: join(root, "tmp"), PATH: "/usr/bin:/bin:/usr/sbin:/sbin", SHELL: onMac ? "/bin/zsh" : "/bin/bash",
  ...session,
  LANG: "en_US.UTF-8", USER: process.env.USER, LOGNAME: process.env.USER,
};
for (const name of ["HOME", "DURE_HOME", "HMUX_DISCOVERY_ROOT", "TMPDIR"]) mkdirSync(env[name], { mode: 0o700 });

// On Linux the system's browser is a stand-in that writes down what it is asked to open.
const opened = join(root, "opened.txt");
if (!onMac) {
  mkdirSync(join(root, "bin"));
  writeFileSync(join(root, "bin/xdg-open"), `#!/bin/sh\necho "$1" >> ${opened}\n`, { mode: 0o755 });
  env.PATH = `${join(root, "bin")}:${env.PATH}`;
}
const systemBrowserOpened = () => existsSync(opened) ? readFileSync(opened, "utf8").trim().split("\n") : [];

const run = (program, args, options = {}) =>
  execFileSync(program, args, { encoding: "utf8", timeout: 60_000, maxBuffer: 16 * 1024 * 1024, ...options });
/** What differs between the app on a Mac and the rehearsal on Linux. */
const platform = onMac ? {
  executable() {
    const bundle = join(work, "app/Dure.app/Contents");
    return join(bundle, "MacOS", run("plutil", ["-extract", "CFBundleExecutable", "raw", "-o", "-", join(bundle, "Info.plist")]).trim());
  },
  captureScreen: (file) => run("screencapture", ["-x", file]),
  captureWindow: (file, id) => run("screencapture", ["-x", "-o", "-l", String(id), file]),
  /** Cmd+Q, then Quit in the question, as a person does. */
  async quit() {
    native("key", "q", "cmd");
    await press(/^Quit$/, { role: button, ms: 15_000 });
  },
} : {
  executable: () => join(work, "app/usr/bin/dure-desktop"),
  captureScreen: (file) => run("import", ["-window", "root", file]),
  captureWindow: (file, id) => run("import", ["-window", String(id), file]),
  /** Closing the last window ends the app on Linux. */
  async quit() { run("wmctrl", ["-i", "-c", `0x${native("window", app.pid).id.toString(16)}`]); },
};
const native = (...args) => {
  const out = run(gui, args.map(String)).trim();
  return out ? JSON.parse(out) : undefined;
};
const cliPath = join(env.HOME, ".local/share/hebbian-ide-cli/current/bin/dure");
/** One `dure … --json` command against the running app: its exit and report. */
function dure(...args) {
  try {
    return { exit: 0, report: JSON.parse(run(cliPath, [...args, "--json"], { env, stdio: ["ignore", "pipe", "pipe"] })) };
  } catch (error) {
    let report;
    try { report = JSON.parse(error.stdout); } catch { report = `${error.stdout ?? ""}${error.stderr ?? ""}`.slice(0, 2000) || error.message; }
    return { exit: error.status ?? -1, report };
  }
}
const onHost = (script) =>
  run("ssh", ["-F", "/dev/null", "-i", join(host, "identity"), "-o", `UserKnownHostsFile=${join(host, "known_hosts")}`,
    "-o", "BatchMode=yes", "-p", "2222", "qa@127.0.0.1", "bash -s"], { input: script, timeout: 120_000, stdio: ["pipe", "pipe", "pipe"] });

async function until(what, ms, probe, every = 400) {
  const deadline = Date.now() + ms;
  let last;
  do {
    try {
      const value = await probe();
      if (value) return value;
      last = undefined;
    } catch (error) { last = error; }
    await sleep(every);
  } while (Date.now() < deadline);
  throw new Error(`no ${what} within ${ms / 1000} s${last ? `: ${last.message}` : ""}`);
}

/** What this Mac gets from its own loopback port. */
function fetchHere(port) {
  try {
    return run("curl", ["-sS", "-m", "20", "-w", " (HTTP %{http_code})", `http://localhost:${port}/`], { stdio: ["ignore", "pipe", "pipe"] }).trim();
  } catch (error) { return `${error.status === 7 ? "refused" : "no answer"} (curl ${error.status})`; }
}
/** Who listens on `port` here, as lsof names them. */
function listenersHere(port) {
  try {
    return run("lsof", ["-nP", `-iTCP:${port}`, "-sTCP:LISTEN"]).trim().split("\n").slice(1)
      .map((line) => { const field = line.split(/\s+/); return `${field[0]} ${field[8]}`; });
  } catch { return []; }
}

let app;
const nameOf = (element) => element.title || element.label || element.value || element.help;
const find = (pattern, { role, where = () => true } = {}) =>
  native("tree", app.pid).filter((element) =>
    [element.title, element.label, element.value, element.help].some((name) => pattern.test(name)) &&
    (!role || role.test(element.role)) && element.width > 0 && where(element));
const see = (pattern, { ms = 20_000, ...options } = {}) =>
  until(`element ${pattern}`, ms, () => find(pattern, options)[0]);
const click = (element, ...how) => native("click", element.x, element.y, ...how);
async function press(pattern, options) {
  const element = await see(pattern, options);
  click(element);
  await sleep(500);
  return nameOf(element);
}
const escape = async () => { native("key", "escape"); await sleep(500); };
const button = /AXButton/;
/** Clicks a word where it is painted: a control whose reported frame is off. */
async function pressPainted(text) {
  const at = await until(`painted ${text}`, 20_000, () => native("ocr", shot("screen", true), text)[0], 1000);
  native("click", at.x, at.y);
  await sleep(500);
}

function shot(name, whole = false) {
  const file = join(shots, `${name}.png`);
  if (whole) platform.captureScreen(file);
  else platform.captureWindow(file, native("window", app.pid).id);
  return file;
}
const steps = [];
async function check(name, body) {
  const began = Date.now();
  const entry = { name };
  steps.push(entry);
  try {
    entry.saw = await body();
    entry.ok = true;
  } catch (error) {
    entry.ok = false;
    entry.error = String(error.message).slice(0, 1500);
    const slug = `failed-${steps.length}`;
    try { shot(slug, true); } catch { /* the app may be gone */ }
    try { writeFileSync(join(shots, `${slug}.json`), JSON.stringify(native("tree", app.pid), null, 1)); } catch { /* same */ }
    try { await closeDialogs(); } catch { /* same */ }
  }
  entry.seconds = Math.round((Date.now() - began) / 100) / 10;
  console.log(`${entry.ok ? "ok  " : "FAIL"} ${name} (${entry.seconds} s) ${JSON.stringify(entry.ok ? entry.saw : entry.error)}`);
  writeFileSync(join(work, "steps.json"), JSON.stringify(steps, null, 2));
  return entry.ok;
}
function require(condition, message) { if (!condition) throw new Error(message); }

let launches = 0;
async function launch() {
  launches += 1;
  const log = openSync(join(work, `app-${launches}.log`), "w");
  const child = spawn(platform.executable(), [], { env, cwd: env.HOME, detached: true, stdio: ["ignore", log, log] });
  app = { pid: child.pid, exited: new Promise((resolve) => child.once("exit", (code, signal) => resolve({ code, signal }))) };
  await until("app window", 120_000, () => native("window", app.pid).width > 300);
  native("front", app.pid);
  await see(/^SSH/, { role: button, ms: 60_000 });
  await until("CLI answer from the app", 120_000, () => dure("client", "observe").exit === 0, 1500);
  return `pid ${app.pid}`;
}
async function quit() {
  native("front", app.pid);
  await sleep(400);
  await platform.quit();
  const ended = await Promise.race([app.exited, sleep(45_000).then(() => undefined)]);
  require(ended, "the app was still running 45 s after Quit");
  return ended;
}
/** Closes the first-run notice, which comes a while after a start and covers
 * the corner of a capture. Not while a dialog is open: the click would miss. */
async function dismissNotice() {
  const title = find(/^Agent tooling needs to be installed\.$/)[0];
  const close = title && find(/^Close$/, { role: button, where: (element) => Math.abs(element.y - title.y) < 16 && element.x > title.x })[0];
  if (!close) return;
  click(close);
  await sleep(600);
}
async function closeDialogs() {
  for (let round = 0; round < 4 && find(/^(Ports on QA Linux|Settings|Quit Dure\?)$/).length > 0; round += 1) await escape();
}

const HOST_NAME = "QA Linux";
let hostId;
const inSidebar = (element) => element.left < 360;
const portsOpen = () => find(/^Ports on QA Linux$/).length > 0;
async function openPorts() {
  if (portsOpen()) return;
  await dismissNotice();
  // The Space list names the Host too; its row with the menu is the SSH tab's.
  if (!find(/^Remote Explorer$/, { where: inSidebar })[0]) await press(/^SSH/, { role: button, where: inSidebar });
  await see(/^Remote Explorer$/, { where: inSidebar });
  click(await see(/^QA Linux/, { role: button, where: inSidebar }), "right");
  await press(/^Ports…$/, { ms: 8_000 });
  await see(/^Ports on QA Linux$/);
  await until("ports read", 60_000, () => find(/^Reading ports…$/).length === 0);
  await sleep(400);
}
const refresh = async () => {
  await press(/^Refresh$/, { role: button });
  await until("finished refresh", 60_000, () => find(/^Refresh$/, { role: button })[0]?.enabled);
  await sleep(400);
};
/** The rows the dialog shows: each port, and whether its button forwards or stops it. */
const dialogRows = () => Object.fromEntries(find(/^(Forward port \d+ to this computer|Stop forwarding port \d+)$/, { role: button })
  .map((element) => nameOf(element).match(/^(Forward|Stop).*port (\d+)/)).map(([, verb, port]) => [port, verb === "Stop" ? "forwarded" : "listed"]));
const cliRows = () => {
  const { exit, report } = dure("client", "host", "ports", hostId);
  require(exit === 0, `dure client host ports exited ${exit}: ${JSON.stringify(report)}`);
  return Object.fromEntries(report.ports.map((row) => [row.port, row.forward ? "forwarded" : "listed"]));
};

/** Leaves the SSH user's web servers running on exactly these ports of the
 * Host, each stopped by the process ID it was started with. */
const serve = (...ports) => onHost(`mkdir -p ~/site ~/run && cd ~/site
echo '<!doctype html><title>QA page</title><h1>Hello from the QA Linux Host</h1>' > index.html
for file in ~/run/*.pid; do
  [ -f "$file" ] || continue
  port=$(basename "$file" .pid)
  case " ${ports.join(" ")} " in *" $port "*) continue ;; esac
  kill "$(cat "$file")" 2>/dev/null; rm "$file"
done
for port in ${ports.join(" ")}; do
  [ -f ~/run/$port.pid ] && kill -0 "$(cat ~/run/$port.pid)" 2>/dev/null && continue
  setsid nohup python3 -m http.server $port </dev/null >~/run/$port.log 2>&1 & echo $! > ~/run/$port.pid
done
for port in ${ports.join(" ")}; do
  for attempt in $(seq 120); do
    (exec 3<>/dev/tcp/127.0.0.1/$port) 2>/dev/null && break
    sleep 0.5
  done
done`);
/** Another user's server on the Host, root's, on 7000 while `on`. */
const serveAsRoot = (on) => onHost(on
  ? "sudo sh -c '[ -f /root/7000.pid ] && kill -0 $(cat /root/7000.pid) 2>/dev/null || { setsid nohup python3 -m http.server 7000 </dev/null >/root/7000.log 2>&1 & echo $! > /root/7000.pid; }'; sleep 2"
  : "sudo sh -c '[ ! -f /root/7000.pid ] || { kill $(cat /root/7000.pid) 2>/dev/null; rm /root/7000.pid; }'; sleep 1");
const MANY = [3000, 4321, 5173, 5432, 6006, 8080, 8787, 8888, 9229, 9999];

let current = "Dark"; // what a fresh home starts with
async function setTheme(theme) {
  if (theme === current) return;
  await press(/^Settings \(SSH/, { role: button });
  await see(/^Search settings$/);
  await pressPainted("Appearance");
  await press(new RegExp(`^${theme}$`), { role: /AXRadioButton|AXButton/ });
  await sleep(800);
  await escape();
  await until("closed settings", 8_000, () => find(/^Choose how Dure is presented in the app window\.$/).length === 0);
  current = theme;
}

console.log("access", JSON.stringify(native("access")));
console.log("display", JSON.stringify(native("display")));

/** Ports from empty to many, in the current theme. Leaves 8000 served and forwarded. */
async function portsTour(theme) {
  await check(`${theme}: Ports of a Host where nothing of the user's listens`, async () => {
    serve();
    await openPorts();
    await see(/Nothing of yours listens on a port there right now\.$/);
    shot(`ports-empty-${theme}`);
    return { rows: dialogRows(), page: await fetchHere(8000) };
  });
  await check(`${theme}: http.server on 8000 is listed with its program`, async () => {
    serve(8000);
    await openPorts();
    await refresh();
    const program = await see(/\bpython3\b/);
    const rows = dialogRows();
    require(JSON.stringify(rows) === '{"8000":"listed"}', `rows: ${JSON.stringify(rows)}`);
    shot(`ports-one-${theme}`);
    const page = await fetchHere(8000);
    require(page.startsWith("refused"), `before Forward this Mac's 8000 answered: ${page}`);
    return { rows, program: nameOf(program), page };
  });
  await check(`${theme}: Forward opens the Host's page at this Mac's localhost:8000`, async () => {
    serve(8000);
    await openPorts();
    await press(/^Forward port 8000 to this computer$/, { role: button });
    await see(/^Stop forwarding port 8000$/, { role: button });
    const address = nameOf(await see(/localhost:8000/));
    const page = await fetchHere(8000);
    require(page.includes("Hello from the QA Linux Host"), `the page was: ${page}`);
    shot(`ports-forwarded-${theme}`);
    const listeners = listenersHere(8000);
    require(listeners.length > 0 && listeners.every((name) => /(127\.0\.0\.1|\[::1\]):8000$/.test(name)), `listeners: ${listeners}`);
    return { address, page, listeners };
  });
  await check(`${theme}: many ports, and none of another user's`, async () => {
    serve(...MANY, 8000);
    serveAsRoot(true);
    await openPorts();
    await refresh();
    const rows = dialogRows();
    shot(`ports-many-${theme}`);
    require(Object.keys(rows).join() === [...MANY, 8000].sort((a, b) => a - b).join(), `rows: ${JSON.stringify(rows)}`);
    return rows;
  });
  await check(`${theme}: a forwarded port whose server stopped says so`, async () => {
    serve();
    serveAsRoot(false);
    await openPorts();
    await refresh();
    await see(/Not listening now/);
    shot(`ports-not-listening-${theme}`);
    const page = await fetchHere(8000);
    await refresh();
    const failure = nameOf(await see(/Nothing answered on port 8000 there at the last try\./));
    shot(`ports-unanswered-${theme}`);
    serve(8000);
    const back = await fetchHere(8000);
    require(back.includes("Hello from"), `after the server came back the page was: ${back}`);
    await escape();
    return { page, failure, back };
  });
}

await check("the app starts in empty homes", launch);
await check("the Host is added with its key's fingerprint", async () => {
  const fingerprint = run("ssh-keygen", ["-lf", join(host, "host_key.pub")]).split(" ")[1];
  const { exit, report } = dure("client", "host", "add", "--hostname", "127.0.0.1", "--port", "2222", "--user", "qa",
    "--identity-file", join(host, "identity"), "--name", HOST_NAME, "--fingerprint", fingerprint);
  require(exit === 0, `exit ${exit}: ${JSON.stringify(report)}`);
  hostId = report.registration.host.id;
  return { trust: report.registration.trust.state, given: report.registration.trust.given?.outcome };
});
if (parts.includes("ports")) {
await portsTour("dark");
await check("Stop closes the forward", async () => {
  await openPorts();
  await press(/^Stop forwarding port 8000$/, { role: button });
  await see(/^Forward port 8000 to this computer$/, { role: button });
  const page = await fetchHere(8000);
  require(page.startsWith("refused"), `after Stop this Mac's 8000 answered: ${page}`);
  await escape();
  return { page, listeners: listenersHere(8000) };
});
await check("the theme changes to Light", () => setTheme("Light"));
await portsTour("light");
}
if (parts.includes("restart")) {
await check("8000 is forwarded before Quit", async () => {
  serve(8000);
  await openPorts();
  if (dialogRows()[8000] !== "forwarded") await press(/^Forward port 8000 to this computer$/, { role: button });
  await see(/^Stop forwarding port 8000$/, { role: button });
  await escape();
  return fetchHere(8000);
});
await check("Quit ends the app and its forward", async () => {
  const ended = await quit();
  const page = await fetchHere(8000);
  require(page.startsWith("refused"), `after Quit this Mac's 8000 answered: ${page}`);
  return { ended, page };
});
await check("the app starts again", launch);
await check("the forward is back after a restart, without opening Ports", async () => {
  serve(8000);
  const page = await until("forwarded page", 60_000, async () => {
    const text = await fetchHere(8000);
    return text.includes("Hello from") && text;
  }, 1000);
  await openPorts();
  const rows = dialogRows();
  shot("ports-after-restart-light");
  require(rows[8000] === "forwarded", `rows: ${JSON.stringify(rows)}`);
  return { page, rows };
});
await check("Stop after the restart closes it", async () => {
  await openPorts();
  await press(/^Stop forwarding port 8000$/, { role: button });
  await see(/^Forward port 8000 to this computer$/, { role: button });
  const page = await fetchHere(8000);
  require(page.startsWith("refused"), `after Stop this Mac's 8000 answered: ${page}`);
  await escape();
  return page;
});
await check("Quit again", quit);
await check("the app starts a third time", launch);
await check("a stopped forward stays closed after a restart", async () => {
  await sleep(20_000);
  const page = await fetchHere(8000);
  const rows = cliRows();
  require(page.startsWith("refused"), `this Mac's 8000 answered: ${page}`);
  require(rows[8000] === "listed", `rows: ${JSON.stringify(rows)}`);
  return { page, rows };
});
}
let pane;
if (parts.includes("links")) {
await check("the theme is Light", () => setTheme("Light"));
await check("an SSH terminal opens on the Host", async () => {
  const observed = dure("client", "observe");
  writeFileSync(join(work, "observe.json"), JSON.stringify(observed, null, 2));
  const spaceId = JSON.stringify(observed.report).match(/"spaces":\[\{[^{}]*?"(?:id|spaceId)":"([^"]+)"/)?.[1];
  require(spaceId, "no Space in client observe");
  dure("client", "space", "show", spaceId);
  const created = run(cliPath, ["client", "pane", "create", "--space-id", spaceId, "--host", hostId, "--json"],
    { env, timeout: 240_000, stdio: ["ignore", "pipe", "pipe"] });
  pane = JSON.parse(created).pane;
  await until("terminal input", 90_000, () => JSON.stringify(dure("client", "pane", "state", pane.panelId).report).includes("terminal.input"), 1500);
  shot("terminal-light");
  return pane;
});
}
let typed = 0;
async function print(text) {
  typed += 1;
  const { exit, report } = dure("client", "pane", "act", pane.panelId, "terminal.input", "--args-json",
    JSON.stringify({ text: `clear; printf '\\n\\n   %s\\n\\n' '${text}'`, appendEnter: true }), "--idempotency-key", `qa-${typed}`);
  require(exit === 0, `terminal.input exited ${exit}: ${JSON.stringify(report)}`);
  await sleep(2_500);
}
/** Finds the address painted in the terminal and Cmd-clicks it. */
async function cmdClickAddress(port, hoverShot) {
  native("front", app.pid);
  await dismissNotice();
  const at = await until(`painted address :${port}`, 20_000, () =>
    native("ocr", shot("screen", true), `localhost:${port}`)[0], 1000);
  native("cmdclick", at.x, at.y, ...(hoverShot ? [join(shots, `${hoverShot}.png`)] : []));
  return at.line;
}
async function terminalLinks(theme, port) {
  await check(`${theme}: Cmd-click on a port nothing of the user's listens on says so`, async () => {
    await print(`http://localhost:${port}/`);
    await cmdClickAddress(port);
    const notice = nameOf(await see(new RegExp(`Nothing of yours listens on port ${port}`), { ms: 30_000 }));
    shot(`link-not-listening-${theme}`);
    return { notice, listeners: listenersHere(port) };
  });
}
if (parts.includes("links")) {
await check("light: Cmd-click on the Host's localhost:8000 opens it in the Browser pane", async () => {
  await print("http://localhost:8000/");
  serve(8000);
  const line = await cmdClickAddress(8000, "link-hover-light");
  const forwarded = await until("forward of 8000", 60_000, () => cliRows()[8000] === "forwarded", 1000);
  await sleep(4_000);
  shot("link-browser-first-light");
  if (systemBrowserOpened().length > 0) {
    require(!find(/^Address$/)[0], "a Browser pane opened as well");
    return { line, forwarded, systemBrowserOpened: systemBrowserOpened(), page: fetchHere(8000) };
  }
  const install = find(/^Install browser$/, { role: button })[0];
  // What the pane says after the press, each text once with when it appeared.
  const said = [];
  if (install && !parts.includes("hold")) {
    for (let attempt = 0; attempt < 4; attempt += 1) {
      const offered = find(/^Install browser$/, { role: button })[0];
      if (!offered) break;
      if (offered.enabled) click(offered);
      await sleep(1_500);
    }
    const pressed = Date.now();
    while (Date.now() - pressed < 12_000) {
      const texts = find(/Apple Silicon|Download the browser|Downloading|did not finish|could not/).map(nameOf).join(" | ") || "(nothing)";
      if (said.at(-1)?.texts !== texts) {
        said.push({ ms: Date.now() - pressed, texts });
        shot(`link-browser-install-${said.length}`);
      }
      await sleep(150);
    }
    if (said.some(({ texts }) => texts.includes("Apple Silicon")) || !onMac) return { line, forwarded, said, page: fetchHere(8000) };
  }
  if (parts.includes("hold")) return { line, forwarded };
  const painted = () => native("ocr", shot("screen", true), "Hello from the QA Linux Host")[0];
  const takeControl = () => find(/^Take control$/, { role: button })[0];
  // Before #2622 a finished install left the address waiting for control.
  let openedByItself = true;
  await until("an installed browser", 300_000, () => painted() || takeControl(), 3000);
  if (!painted()) {
    await sleep(8_000);
    openedByItself = Boolean(painted());
  }
  if (!openedByItself) {
    shot("link-browser-installed-light");
    click(takeControl());
  }
  const page = await until("the page in the Browser pane", 60_000, painted, 2000);
  shot("link-browser-light");
  return { line, forwarded, installedBrowser: Boolean(install), openedByItself, said, page: page.line, served: onHost("tail -n 4 ~/run/8000.log") };
});
if (!parts.includes("hold")) {
await check("light: Ports then lists that forward", async () => {
  await openPorts();
  const rows = dialogRows();
  shot("ports-after-link-light");
  require(rows[8000] === "forwarded", `rows: ${JSON.stringify(rows)}`);
  await escape();
  return rows;
});
await terminalLinks("light", 9999);
await check("light: Cmd-click in a terminal while another pane has the focus", async () => {
  await print("http://localhost:9997/");
  click(find(/^Address$/)[0] ?? await see(/^Default agent$/));
  await sleep(500);
  await cmdClickAddress(9997);
  const seen = async (ms) => { try { return nameOf(await see(/Nothing of yours listens on port 9997/, { ms })); } catch { return undefined; } };
  const first = await seen(15_000);
  if (first) return { first };
  await cmdClickAddress(9997);
  throw new Error(`the first click showed nothing in 15 s; a second one: ${await seen(15_000)}`);
});
await check("Cmd-click on a port of another user's opens nothing", async () => {
  serveAsRoot(true);
  await print("http://localhost:7000/");
  await cmdClickAddress(7000);
  const notice = nameOf(await see(/Nothing of yours listens on port 7000/, { ms: 30_000 }));
  return { notice, listeners: listenersHere(7000) };
});
await check("the theme changes to Dark", () => setTheme("Dark"));
await check("dark: the Browser pane and the terminal", async () => { shot("link-browser-dark"); });
await terminalLinks("dark", 9998);
}
}
if (parts.includes("cli")) {
await check("CLI: the list, --stop and --forward each match Ports", async () => {
  serve(5173, 8000);
  const seen = {};
  const compare = async (label, args) => {
    const answer = args ? dure("client", "host", "ports", hostId, ...args) : undefined;
    require(!answer || answer.exit === 0, `${label} exited ${answer?.exit}: ${JSON.stringify(answer?.report)}`);
    const cli = cliRows();
    await openPorts();
    await refresh();
    const dialog = dialogRows();
    await escape();
    require(JSON.stringify(cli) === JSON.stringify(dialog), `${label}: CLI ${JSON.stringify(cli)}, Ports ${JSON.stringify(dialog)}`);
    seen[label] = { rows: cli, page: await fetchHere(8000), answer: answer?.report.forwarded ?? answer?.report.stopped };
  };
  await compare("list");
  await compare("--stop 8000", ["--stop", "8000"]);
  require(seen["--stop 8000"].page.startsWith("refused"), `after --stop the page was: ${seen["--stop 8000"].page}`);
  await compare("--forward 8000", ["--forward", "8000"]);
  require(seen["--forward 8000"].page.includes("Hello from"), `after --forward the page was: ${seen["--forward 8000"].page}`);
  await compare("--stop 8000 again", ["--stop", "8000"]);
  const text = run(cliPath, ["client", "host", "ports", hostId], { env });
  return { ...seen, text };
});
await check("CLI: a port nothing of the user's listens on is not forwarded", async () => {
  const refused = [7000, 9999].map((port) => dure("client", "host", "ports", hostId, "--forward", String(port)));
  require(refused.every(({ exit }) => exit !== 0), JSON.stringify(refused));
  return refused;
});
}
// Leaves the app open for a look by hand until the file appears.
if (parts.includes("hold")) await until("release file", 900_000, () => existsSync(join(work, "release")), 2000);
await check("Quit at the end", quit);

const failed = steps.filter(({ ok }) => !ok);
console.log(`${steps.length - failed.length} of ${steps.length} checks passed`);
process.exitCode = failed.length ? 1 : 0;
if (existsSync(join(shots, "screen.png"))) console.log(`evidence in ${work}`);
console.log(readFileSync(join(work, "steps.json"), "utf8").length, "bytes of results");
