// #1402: the driver of scripts/qa/team-two-app-smoke.sh. Two real Dure apps,
// each in roots of its own under one disposable run root, each driven over
// WebDriver (tauri-driver and WebKitWebDriver) through its own window, by
// the words the window shows. A screenshot of both windows is kept at every
// step, and what both windows show is kept when a step fails.
import { spawn } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { hostedByAnApp, startLocalRelay } from "./phone-hub-harness.mjs";

const [appTree, relayBinary, evidence] = process.argv.slice(2);
if (!appTree || !relayBinary || !evidence) {
  throw new Error("usage: team-two-app-driver.mjs <app tree> <dure-relay> <evidence directory>");
}
const application = path.resolve(appTree, "bin/dure-desktop");
const STEP_MS = Number(process.env.DURE_QA_STEP_MS || 90_000);
// Under the evidence directory. A run that fails keeps it, so the apps' and
// backends' own logs stay; the keys in it are test files of this run and
// nothing else. A run that passes removes it: the two apps' data is over a
// gigabyte.
fs.mkdirSync(evidence, { recursive: true });
const runRoot = fs.mkdtempSync(path.join(path.resolve(evidence), "run-"));
const log = (line) => {
  const stamped = `${new Date().toISOString()} ${line}`;
  console.log(stamped);
  fs.appendFileSync(path.join(evidence, "steps.log"), `${stamped}\n`);
};

/** A person's own roots: HOME, DURE_HOME, Hmux discovery and the XDG
 * directories, all under the run root and never the account's. */
function person(name) {
  const base = path.join(runRoot, name);
  const home = path.join(base, "home");
  const env = {
    ...process.env,
    HOME: home,
    DURE_HOME: path.join(home, ".dure"),
    HMUX_DISCOVERY_ROOT: path.join(home, "hmux-discovery"),
    XDG_DATA_HOME: path.join(home, ".local/share"),
    XDG_CONFIG_HOME: path.join(home, ".config"),
    XDG_CACHE_HOME: path.join(home, ".cache"),
    XDG_STATE_HOME: path.join(home, ".local/state"),
    XDG_RUNTIME_DIR: path.join(base, "run"),
    DURE_QA_TEAM_LINK: "1",
    DURE_TEAM_QA_KEYS: "1",
  };
  for (const key of ["DURE_HOME", "HMUX_DISCOVERY_ROOT", "XDG_DATA_HOME", "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_RUNTIME_DIR"]) {
    fs.mkdirSync(env[key], { recursive: true, mode: 0o700 });
  }
  if (!env.DURE_HOME.startsWith(runRoot)) throw new Error("DURE_HOME escaped the run root");
  return { name, home, env };
}

const handedOut = new Set();
/** A port nothing listens on now and this run has not handed out before. */
async function freePort() {
  for (;;) {
    const port = await new Promise((resolve, reject) => {
      const server = net.createServer();
      server.once("error", reject);
      server.listen(0, "127.0.0.1", () => {
        const { port: bound } = server.address();
        server.close(() => resolve(bound));
      });
    });
    if (!handedOut.has(port)) {
      handedOut.add(port);
      return port;
    }
  }
}

async function listening(port, deadline) {
  while (Date.now() < deadline) {
    const open = await new Promise((resolve) => {
      const socket = net.connect(port, "127.0.0.1", () => {
        socket.end();
        resolve(true);
      });
      socket.once("error", () => resolve(false));
    });
    if (open) return true;
    await new Promise((resolve) => setTimeout(resolve, 200));
  }
  return false;
}

/** An XPath string literal for `text`, whatever quotes it holds. */
function quoted(text) {
  if (!text.includes("'")) return `'${text}'`;
  if (!text.includes('"')) return `"${text}"`;
  return `concat(${text.split("'").map((part) => `'${part}'`).join(`, "'", `)})`;
}

const buttonContaining = (text) =>
  `//*[(self::button or @role='menuitem' or @role='button' or @role='tab' or self::a)][contains(normalize-space(.), ${quoted(text)})]`;
const button = (text) =>
  `//*[(self::button or @role='menuitem' or @role='button' or @role='tab' or self::a)][normalize-space(.)=${quoted(text)} or @aria-label=${quoted(text)}]`;
const containing = (text) => `//*[contains(normalize-space(.), ${quoted(text)}) and not(.//*[contains(normalize-space(.), ${quoted(text)})])]`;
const field = (label) =>
  `(//label[normalize-space(.)=${quoted(label)}]/following::*[self::input or self::textarea][1])`;

/** The composer of the channel both write in. */
const inPlans = `//textarea[@placeholder='Message #plans' or @placeholder='Message plans']`;

/** One app's window, over its own tauri-driver. */
class Window {
  constructor(who) {
    this.who = who;
  }

  async start() {
    this.port = await freePort();
    const nativePort = await freePort();
    // Its own session bus, so the two apps never take each other for an
    // instance already running.
    this.driver = spawn("dbus-run-session", ["--", "tauri-driver", "--port", String(this.port),
      "--native-port", String(nativePort)], {
      env: this.who.env,
      detached: true,
      stdio: ["ignore", fs.openSync(path.join(evidence, `${this.who.name}-driver.log`), "a"),
        fs.openSync(path.join(evidence, `${this.who.name}-driver.log`), "a")],
    });
    if (!(await listening(this.port, Date.now() + 20_000))) {
      throw new Error(`${this.who.name}: tauri-driver did not listen`);
    }
    const session = await this.call("POST", "/session", {
      capabilities: { alwaysMatch: { "tauri:options": { application } } },
    }, false);
    this.session = session.sessionId;
    log(`${this.who.name}: the app is open`);
  }

  async call(method, route, body, inSession = true) {
    const url = `http://127.0.0.1:${this.port}${inSession ? `/session/${this.session}` : ""}${route}`;
    const response = await fetch(url, {
      method,
      headers: { "content-type": "application/json" },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    const answer = await response.json();
    if (answer.value && answer.value.error) {
      const error = new Error(`${this.who.name} ${method} ${route}: ${answer.value.error}: ${answer.value.message}`);
      error.code = answer.value.error;
      throw error;
    }
    return answer.value;
  }

  async find(xpath) {
    const found = await this.call("POST", "/elements", { using: "xpath", value: xpath });
    for (const each of found) {
      const element = Object.values(each)[0];
      const shown = await this.call("GET", `/element/${element}/displayed`).catch(() => false);
      if (shown) return element;
    }
    return undefined;
  }

  async waitFor(xpath, what = xpath, ms = STEP_MS) {
    const deadline = Date.now() + ms;
    for (;;) {
      const element = await this.find(xpath).catch(() => undefined);
      if (element) return element;
      if (Date.now() > deadline) throw new Error(`${this.who.name}: timed out waiting for ${what}`);
      await new Promise((resolve) => setTimeout(resolve, 500));
    }
  }

  async click(xpath, what) {
    const element = await this.waitFor(xpath, what);
    try {
      await this.call("POST", `/element/${element}/click`, {});
    } catch (error) {
      // Something drawn over it, such as a notice in a corner: click it as
      // a script does, and say so.
      if (error.code !== "element click intercepted" && error.code !== "element not interactable") throw error;
      // Looked up again: it may have been drawn anew meanwhile.
      log(`${this.who.name}: ${what ?? xpath} is covered, clicking it by script`);
      await this.clickUnhovered(xpath, what ?? xpath);
      return;
    }
    log(`${this.who.name}: clicked ${what ?? xpath}`);
  }

  async type(xpath, text, what) {
    const element = await this.waitFor(xpath, what);
    await this.call("POST", `/element/${element}/clear`, {}).catch(() => {});
    await this.call("POST", `/element/${element}/value`, { text });
    log(`${this.who.name}: typed into ${what ?? xpath}`);
  }

  /** Clicks what shows only on hover, or under a notice: the first match,
   * shown or not, clicked by script. One drawn anew in between is looked up
   * again. */
  async clickUnhovered(xpath, what) {
    const deadline = Date.now() + STEP_MS;
    for (;;) {
      const found = await this.call("POST", "/elements", { using: "xpath", value: xpath }).catch(() => []);
      if (found.length > 0) {
        const clicked = await this.call("POST", "/execute/sync", {
          script: "if (!arguments[0] || !arguments[0].isConnected) return false; arguments[0].click(); return true;",
          args: [found[0]],
        });
        if (!clicked) continue;
        log(`${this.who.name}: clicked ${what} by script`);
        return;
      }
      if (Date.now() > deadline) throw new Error(`${this.who.name}: timed out waiting for ${what}`);
      await new Promise((resolve) => setTimeout(resolve, 500));
    }
  }

  async gone(xpath, what, ms = STEP_MS) {
    const deadline = Date.now() + ms;
    while (await this.find(xpath).catch(() => undefined)) {
      if (Date.now() > deadline) throw new Error(`${this.who.name}: ${what} still shows`);
      await new Promise((resolve) => setTimeout(resolve, 500));
    }
    log(`${this.who.name}: ${what} no longer shows`);
  }

  async value(xpath, what) {
    const element = await this.waitFor(xpath, what);
    return this.call("GET", `/element/${element}/property/value`);
  }

  async text(xpath, what) {
    const element = await this.waitFor(xpath, what);
    return this.call("GET", `/element/${element}/text`);
  }

  async shown() {
    return this.call("POST", "/execute/sync", { script: "return document.body.innerText", args: [] });
  }

  async shot(name) {
    const png = await this.call("GET", "/screenshot");
    fs.writeFileSync(path.join(evidence, `${name}-${this.who.name}.png`), Buffer.from(png, "base64"));
  }

  async close() {
    if (this.session) await this.call("DELETE", "").catch(() => {});
    if (this.driver?.pid) {
      try {
        process.kill(-this.driver.pid, "SIGTERM");
      } catch (error) {
        if (error.code !== "ESRCH") throw error;
      }
    }
  }
}

/** Whatever of this run is still running once its apps and backends are
 * stopped: processes whose environment names this run's root, a path no
 * other run has. They are named in the log and asked to stop, and their
 * number is returned. */
function stopLeftovers() {
  let found = 0;
  for (const pid of fs.readdirSync("/proc").filter((name) => /^\d+$/.test(name))) {
    if (Number(pid) === process.pid) continue;
    let environment;
    let command;
    try {
      environment = fs.readFileSync(`/proc/${pid}/environ`, "utf8");
      command = fs.readFileSync(`/proc/${pid}/cmdline`, "utf8").split("\0").join(" ").trim();
    } catch {
      continue;
    }
    if (!command || !environment.includes(runRoot)) continue;
    found += 1;
    log(`left running: ${pid} ${command.slice(0, 160)}; stopping it`);
    try {
      process.kill(Number(pid), "SIGTERM");
    } catch (error) {
      if (error.code !== "ESRCH") throw error;
    }
  }
  return found;
}

/** Every file under `directory`, by its path below it. */
function filesUnder(directory) {
  const found = [];
  const walk = (at) => {
    for (const entry of fs.readdirSync(at, { withFileTypes: true })) {
      const next = path.join(at, entry.name);
      if (entry.isDirectory()) walk(next);
      else found.push(path.relative(directory, next));
    }
  };
  if (fs.existsSync(directory)) walk(directory);
  return found.sort();
}

/** A person's own backend: the process its descriptor names, only while
 * that process is a `serve` with this person's DURE_HOME (a path no other
 * run has), and the QA variables it was started with. */
function backendOf(who) {
  let pid;
  try {
    const descriptor = path.join(who.env.DURE_HOME, "backend/control-plane.json");
    pid = JSON.parse(fs.readFileSync(descriptor, "utf8")).processId;
  } catch {
    return undefined;
  }
  if (!Number.isInteger(pid) || pid <= 1) return undefined;
  let command;
  let environment;
  try {
    command = fs.readFileSync(`/proc/${pid}/cmdline`, "utf8").split("\0");
    environment = fs.readFileSync(`/proc/${pid}/environ`, "utf8").split("\0");
  } catch {
    return undefined;
  }
  if (!command.some((part) => part.endsWith("dure-control-plane")) || !command.includes("serve")) return undefined;
  if (!environment.includes(`DURE_HOME=${who.env.DURE_HOME}`)) return undefined;
  const switches = environment.filter((entry) =>
    entry === "DURE_QA_TEAM_LINK=1" || entry === "DURE_TEAM_QA_KEYS=1");
  return { pid, switches };
}

/** Stops a person's backend, which their app started in a session of its
 * own and leaves running when it quits: by the pid its descriptor names,
 * checked to be this person's, and its process group when it leads one. */
async function stopBackend(who) {
  const backend = backendOf(who);
  if (!backend) return;
  const { pid } = backend;
  const stat = fs.readFileSync(`/proc/${pid}/stat`, "utf8");
  const group = Number(stat.slice(stat.lastIndexOf(")") + 2).split(" ")[2]);
  const target = group === pid ? -pid : pid;
  const signal = (name) => {
    try {
      process.kill(target, name);
    } catch (error) {
      if (error.code !== "ESRCH") throw error;
    }
  };
  signal("SIGTERM");
  const deadline = Date.now() + 10_000;
  while (backendOf(who) && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 200));
  }
  if (backendOf(who)) signal("SIGKILL");
  log(`${who.name}: stopped the backend (${target < 0 ? "process group " : ""}${pid})`);
}

/** What a confirm row looks like now: whether it is there, the notice
 * under its message, and what holds the focus. */
async function confirmState(window) {
  return window.call("POST", "/execute/sync", {
    script: `const row = document.querySelector('[data-slot="inline-confirm"]');
      const notices = [...document.querySelectorAll('[data-slot="team-notice"]')].map((each) => each.textContent);
      const focused = document.activeElement;
      return JSON.stringify({
        row: row ? row.textContent : null,
        notices,
        focused: focused ? focused.outerHTML.slice(0, 200) : null,
      });`,
    args: [],
  });
}

/** Presses the confirm button of the open confirm row, the button itself,
 * by a WebDriver click, and records the row before, right after and a
 * second after. */
async function pressConfirm(window, label, what) {
  const confirm = `//*[@data-slot='inline-confirm']//button[normalize-space(.)=${quoted(label)}]`;
  const element = await window.waitFor(confirm, `the ${what} confirm`);
  const [reference] = await window.call("POST", "/elements", { using: "xpath", value: confirm });
  const markup = await window.call("POST", "/execute/sync", {
    script: "return arguments[0] ? arguments[0].outerHTML.slice(0, 300) : 'no element'",
    args: [reference],
  });
  log(`${window.who.name}: ${what} confirm button: ${markup}`);
  log(`${window.who.name}: before the press: ${await confirmState(window)}`);
  // A real click, which lands only where the button is on top. A list
  // still scrolling to the message just sent can put a neighbour there for
  // a moment: what is there is recorded and the click tried again, and a
  // button that stays covered fails the step.
  for (let attempt = 1; ; attempt += 1) {
    try {
      await window.call("POST", `/element/${element}/click`, {});
      break;
    } catch (error) {
      if (!/intercepted/.test(error.message) || attempt === 3) throw error;
      const over = await window
        .call("POST", "/execute/sync", {
          script: `const button = arguments[0];
            if (!button || !button.isConnected) return "nothing: the button is gone";
            const box = button.getBoundingClientRect();
            const at = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
            return at ? at.outerHTML.slice(0, 200) : "nothing";`,
          args: [{ "element-6066-11e4-a52f-4f735a6ec74f": element }],
        })
        .catch((reason) => `(unreadable: ${reason.message})`);
      log(`${window.who.name}: the ${what} click was intercepted by ${over}; trying again`);
      await new Promise((resolve) => setTimeout(resolve, 500));
    }
  }
  log(`${window.who.name}: pressed ${label} (WebDriver element click on the row's button)`);
  log(`${window.who.name}: right after: ${await confirmState(window)}`);
  await new Promise((resolve) => setTimeout(resolve, 1_000));
  log(`${window.who.name}: a second after: ${await confirmState(window)}`);
}

/** Times, inside each page and on the one clock both pages share, when a
 * marked message is sent (Enter in the composer) and when a node holding it
 * is added; and when the removed line first shows. Installed once. */
async function installTimers(window) {
  await window.call("POST", "/execute/sync", {
    script: `if (!window.__qaTimes) {
        const times = { sent: {}, seen: {}, removedAt: null, takeDownAt: null };
        window.__qaTimes = times;
        const mark = /lat-(\\d+)-x/;
        const note = (node) => {
          const text = node.nodeType === 3 ? node.data : node.textContent || "";
          for (const found of text.matchAll(/lat-(\\d+)-x/g)) {
            if (!(found[1] in times.seen)) times.seen[found[1]] = Date.now();
          }
          if (times.removedAt === null && text.includes("This message was removed.")) times.removedAt = Date.now();
        };
        new MutationObserver((records) => {
          for (const record of records) {
            if (record.type === "characterData") note(record.target);
            for (const added of record.addedNodes) note(added);
          }
        }).observe(document.body, { childList: true, subtree: true, characterData: true });
        document.addEventListener("keydown", (event) => {
          const target = event.target;
          if (event.key !== "Enter" || !target || target.tagName !== "TEXTAREA") return;
          const found = mark.exec(target.value);
          if (found) times.sent[found[1]] = Date.now();
        }, true);
        document.addEventListener("click", (event) => {
          const button = event.target && event.target.closest && event.target.closest('[data-slot="inline-confirm"] button');
          if (button && button.textContent.trim() === "Take down") times.takeDownAt = Date.now();
        }, true);
      }`,
    args: [],
  });
}

const timesOf = async (window) =>
  JSON.parse(await window.call("POST", "/execute/sync", { script: "return JSON.stringify(window.__qaTimes)", args: [] }));

function percentile(sorted, fraction) {
  if (sorted.length === 0) return NaN;
  const at = Math.min(sorted.length - 1, Math.ceil(fraction * sorted.length) - 1);
  return sorted[Math.max(0, at)];
}

/** Sends `count` marked messages from `sender`, one at a time, each once
 * the last has shown in `receiver`, and returns the send-to-shown gaps. */
async function timeMessages(sender, receiver, count, first) {
  const gaps = [];
  for (let index = first; index < first + count; index += 1) {
    const element = await sender.waitFor(inPlans, "the composer");
    await sender.call("POST", `/element/${element}/value`, { text: `lat-${index}-x\uE007` });
    const deadline = Date.now() + 30_000;
    let seen;
    while (Date.now() < deadline) {
      const theirs = await timesOf(receiver);
      if (String(index) in theirs.seen) {
        seen = theirs.seen[String(index)];
        break;
      }
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
    const mine = await timesOf(sender);
    const sent = mine.sent[String(index)];
    if (seen === undefined || sent === undefined) {
      log(`latency: message ${index} from ${sender.who.name} never showed in ${receiver.who.name}'s window`);
      gaps.push(Infinity);
      continue;
    }
    gaps.push(seen - sent);
  }
  return { gaps };
}

function summary(name, values) {
  const sorted = [...values].sort((a, b) => a - b);
  return `${name}: n=${sorted.length} p50=${percentile(sorted, 0.5)} ms p95=${percentile(sorted, 0.95)} ms min=${sorted[0]} ms max=${sorted[sorted.length - 1]} ms`;
}

/** Opens Settings from the rail's gear, and checks its dialog came. */
async function openSettings(window) {
  const gear = `//button[starts-with(@aria-label, 'Settings')]`;
  await window.click(gear, "Settings");
  const dialog = "//*[@role='dialog']";
  const came = await window.waitFor(dialog, "the Settings dialog", 5_000).catch(() => undefined);
  if (came) return;
  const focused = await window
    .call("POST", "/execute/sync", { script: "return document.activeElement && document.activeElement.outerHTML.slice(0, 300)", args: [] })
    .catch((error) => error.message);
  log(`${window.who.name}: no Settings dialog after the click; focused: ${focused}`);
  await window.shot("settings-missing");
  await window.clickUnhovered(gear, "Settings, by script");
  await window.waitFor(dialog, "the Settings dialog");
}

const closeSettings = (window) =>
  window.call("POST", "/actions", {
    actions: [{ type: "key", id: "keyboard", actions: [{ type: "keyDown", value: "\uE00C" }, { type: "keyUp", value: "\uE00C" }] }],
  });

const teamChat = (on) => `//button[@role='switch' and @aria-label='Team chat' and @aria-checked='${on}']`;

/** Settings → Workspaces, with team chat's switch. The app offers it once
 * its backend answers, which it asks again by itself; until then Settings
 * has no such page. */
async function openWorkspaces(window) {
  const deadline = Date.now() + STEP_MS;
  for (;;) {
    await openSettings(window);
    if (await window.waitFor(button("Workspaces"), "Workspaces", 3_000).catch(() => undefined)) break;
    if (Date.now() > deadline) throw new Error(`${window.who.name}: Settings never offered Workspaces`);
    await closeSettings(window);
    log(`${window.who.name}: no team chat offered yet; closed Settings to look again`);
    await new Promise((resolve) => setTimeout(resolve, 2_000));
  }
  await window.click(button("Workspaces"), "Settings → Workspaces");
}

/** Turns team chat on in a fresh app, as its person does, and starts with
 * what that offers. */
async function start(window, words) {
  if (await window.find(button("Channels")).catch(() => undefined)) {
    throw new Error(`${window.who.name}: the Channels tab shows before team chat was turned on`);
  }
  await openWorkspaces(window);
  await window.waitFor(teamChat(false), "team chat, off");
  if (await window.find(buttonContaining(words)).catch(() => undefined)) {
    throw new Error(`${window.who.name}: "${words}" is offered while team chat is off`);
  }
  await window.shot(`team-chat-off-${step}`);
  await window.click(teamChat(false), "Team chat");
  await window.waitFor(teamChat(true), "team chat, on");
  await window.click(buttonContaining(words), words);
}

let step = 0;
async function both(name, windows) {
  step += 1;
  const label = `${String(step).padStart(2, "0")}-${name}`;
  for (const window of windows) await window.shot(label).catch((error) => log(`shot failed: ${error.message}`));
}

/** What the Channels tab shows while team chat is off: that it is, with the
 * workspace by its name and never by an id, and nothing of its channels. The
 * window is on that tab, and turning it off leaves it there. */
async function showsOff(window) {
  await window.waitFor(containing("Team chat is off"), "Team chat is off");
  // Read from the window's text: WebDriver does not count the workspace's
  // header, which may be cut short, as displayed.
  const deadline = Date.now() + STEP_MS;
  let shown = String(await window.shown());
  while (!shown.includes("Harbor")) {
    if (Date.now() > deadline) throw new Error(`${window.who.name}: Harbor isn't named while team chat is off`);
    await new Promise((resolve) => setTimeout(resolve, 500));
    shown = String(await window.shown());
  }
  if (/org[_-]/.test(shown)) throw new Error(`${window.who.name}: an id shows while team chat is off`);
  if (shown.includes("plans") || shown.includes("hello from")) {
    throw new Error(`${window.who.name}: a channel still shows while team chat is off`);
  }
}

/** Team chat turned off and on again, by the host's person and then by a
 * member: off, nobody gets through and nothing is lost; on, all of it is
 * back by itself. The host's stays off when its app and backend restart. */
async function offAndOnAgain(host, member) {
  await openWorkspaces(host);
  await host.click(teamChat(true), "Team chat");
  await host.waitFor(`//*[@role='alertdialog'][contains(@aria-label, "Members can't reach Harbor until you turn it on again")]`, "the question, with Harbor's name");
  await both("turn-off-question", [host, member]);
  await host.click(button("Turn off"), "Turn off");
  await host.waitFor(teamChat(false), "team chat, off");
  await host.waitFor(containing("Paused"), "Harbor, paused");
  await both("turned-off", [host, member]);
  await closeSettings(host);
  await showsOff(host);
  await both("host-off", [host, member]);

  // What a member writes meanwhile is kept in the member's app.
  await member.type(inPlans, "written while Ada was off\uE007", "the composer");
  await member.waitFor(containing("Not sent yet"), "Zoe's message, not sent yet");
  // It is kept above the composer, and no longer in it.
  if ((await member.value(inPlans, "the composer")) !== "") throw new Error("the message kept is still in the composer");
  await both("member-writes", [host, member]);

  // The choice outlives the app and its backend.
  const before = backendOf(host.who);
  await host.close();
  await stopBackend(host.who);
  await host.start();
  // It opens where it was left, on Channels, without a click: one on the tab
  // that is open would fold the sidebar.
  await showsOff(host);
  const after = backendOf(host.who);
  if (!after || after.pid === before?.pid) throw new Error("the host's backend did not start again");
  log(`${host.who.name}: still off with a new app and backend (${before?.pid} → ${after.pid})`);
  await both("host-off-after-restart", [host, member]);

  await host.click(button("Turn on"), "Turn on");
  await host.waitFor(containing("hello from Zoe"), "what was written before");
  // It stayed on Channels by itself, where it was turned on.
  await host.waitFor(inPlans, "the plans channel");
  await member.click(button("Try again"), "Try again on the message kept");
  await host.waitFor(containing("written while Ada was off"), "what Zoe wrote meanwhile");
  await member.gone(containing("Not sent yet"), "that Zoe's message isn't sent");
  // Zoe sees it in the conversation right away: her app has waited longer and
  // longer for Ada's computer by now, and doesn't wait that out.
  await member.waitFor(containing("written while Ada was off"), "Zoe's message in the conversation", 3_000);
  await both("host-on-again", [host, member]);

  // A member hosts nothing, so there is nobody to ask for.
  await openWorkspaces(member);
  await member.click(teamChat(true), "Team chat");
  await member.waitFor(teamChat(false), "team chat, off");
  await closeSettings(member);
  await showsOff(member);
  await host.type(inPlans, "written while Zoe was off\uE007", "the composer");
  await host.waitFor(containing("written while Zoe was off"), "Ada's message");
  await both("member-off", [host, member]);
  await member.click(button("Turn on"), "Turn on");
  await member.waitFor(containing("written while Zoe was off"), "what Ada wrote meanwhile");
  await both("member-on-again", [host, member]);
}

const relay = await startLocalRelay({ relayBinary });
log(`relay on ${relay.endpoint}`);
const ada = person("ada");
const zoe = person("zoe");
// Ada's app hosted its hub on this run's relay before: it hosts again as it
// starts, and its backend founds workspaces on that route.
hostedByAnApp(path.join(ada.env.XDG_DATA_HOME, "io.hebbian.ade"), { relay: relay.endpoint });
const owner = new Window(ada);
const joiner = new Window(zoe);
const windows = [owner, joiner];
let failed;
const unfinished = [];
try {
  await owner.start();
  await joiner.start();
  await both("open", windows);
  // Each app's backend, started by the app, with both QA variables.
  const started = Date.now() + STEP_MS;
  let backends = [ada, zoe].map(backendOf);
  while (backends.some((backend) => !backend) && Date.now() < started) {
    await new Promise((resolve) => setTimeout(resolve, 1_000));
    backends = [ada, zoe].map(backendOf);
  }
  log(`backends: ${JSON.stringify(backends)}`);
  for (const [who, backend] of [[ada, backends[0]], [zoe, backends[1]]]) {
    if (!backend) throw new Error(`${who.name}'s app started no backend of its own`);
    if (backend.switches.length !== 2) {
      throw new Error(`${who.name}'s backend was started with ${JSON.stringify(backend.switches)}, not both QA variables`);
    }
  }

  // Create: Ada's app founds Harbor on her own backend.
  await start(owner, "Create a workspace");
  await owner.type(field("Workspace name"), "Harbor", "the workspace name");
  await owner.type(field("Your name"), "Ada", "Ada's name");
  await both("create-filled", windows);
  await owner.click(button("Create"), "Create");
  await owner.waitFor(containing("Harbor is ready"), "Harbor is ready");
  await both("created", windows);
  await owner.click(button("Not now"), "Not now");
  // With a workspace hosted here, the Channels tab shows.
  await owner.click(button("Channels"), "the Channels tab");

  // A channel the invite takes Zoe into.
  await owner.click(button("Create a channel"), "Create a channel");
  // Named inline in the sidebar, and made on Enter.
  await owner.type(`(//input[@type='text' or not(@type)])[last()]`, "plans\uE007", "the channel name, then Enter");
  await owner.waitFor(`//*[not(self::input)][normalize-space(.)='plans' or normalize-space(.)='# plans' or normalize-space(.)='#plans']`, "the plans channel");

  // Invite: a member link that takes Zoe into plans.
  await owner.click(buttonContaining("Switch workspace"), "the workspace menu");
  // A menu item counts as shown to WebDriver only once the menu settles:
  // its words are on the screen, and it is clicked as a script does.
  await owner.clickUnhovered(`//*[@role='menuitem'][contains(normalize-space(.), 'Invite people to Harbor')]`, "Invite people");
  const plansChoice = `//*[@role='checkbox'][contains(normalize-space(.), 'plans')]`;
  await owner.click(plansChoice, "plans in the invite");
  await owner.waitFor(`${plansChoice}[@aria-checked='true']`, "plans chosen");
  await both("invite-filled", windows);
  await owner.click(button("Make link"), "Make link");
  const link = await owner.value(`//*[@role='dialog']//input[starts-with(@value, 'dure-team:') or @readonly]`, "the invite link");
  if (!link.startsWith("dure-team:")) throw new Error(`not an invite link: ${link}`);
  log(`Ada's app made an invite link of ${link.length} characters`);
  await both("invite-link", windows);
  await owner.click(button("Done"), "Done");

  // Join: Zoe pastes the link and gives her name.
  await start(joiner, "Join");
  await joiner.type(field("Invite link"), link, "the invite link");
  await joiner.waitFor(containing("Invited by Ada"), "the invite's preview");
  await joiner.type(field("Your name"), "Zoe", "Zoe's name");
  await both("join-filled", windows);
  await joiner.click(button("Join"), "Join");

  // Admit: Ada's app shows Zoe waiting, and the number both apps compute.
  await owner.click(buttonContaining("Waiting to join"), "the waiting row");
  await owner.waitFor(containing("Test build · number"), "the owner's test number");
  const ownersNumber = (await owner.text(containing("Test build · number"))).replace(/\D/g, "");
  await joiner.waitFor(containing("Read this number to Ada"), "the joiner's number");
  const joinersScreen = String(await joiner.shown());
  const joinersNumber = (joinersScreen.match(/Read this number to Ada[\s\S]*?(\d{3}) ?(\d{3})/) ?? [])
    .slice(1)
    .join("");
  log(`numbers: Ada's app ${ownersNumber}, Zoe's app ${joinersNumber}`);
  await both("numbers", windows);
  if (!ownersNumber || ownersNumber !== joinersNumber) throw new Error("the two apps show different numbers");
  await owner.click(button("Admit"), "Admit");
  await owner.waitFor(containing("“Zoe” is in."), "Zoe is in");
  await both("admitted", windows);
  await owner.click(`//*[@role='dialog']//button[normalize-space(.)='Close']`, "Close the waiting dialog");
  await joiner.click(button("Ada said it matched"), "Ada said it matched");
  await joiner.waitFor(containing("You're in Harbor"), "You're in Harbor");
  await both("joined", windows);
  await joiner.click(button("Open Harbor"), "Open Harbor");
  await joiner.click(button("Channels"), "the Channels tab");

  // Chat: both post in plans and each app shows both.
  for (const [window, words] of [[owner, "hello from Ada"], [joiner, "hello from Zoe"]]) {
    if (!(await window.find(inPlans).catch(() => undefined))) {
      await window.click(`//*[(self::button or self::a or @role='button' or @role='option' or @role='treeitem')][contains(normalize-space(.), 'plans')]`, "plans");
    }
    await window.type(inPlans, `${words}\uE007`, "the composer");
  }
  for (const window of windows) {
    await window.waitFor(containing("hello from Ada"), "Ada's message");
    await window.waitFor(containing("hello from Zoe"), "Zoe's message");
  }
  await both("chat", windows);

  await offAndOnAgain(owner, joiner);

  const rounds = Number(process.env.DURE_QA_LATENCY || 0);
  if (rounds > 0) for (const window of windows) await installTimers(window);

  // Take down: Ada takes Zoe's message down from its actions, and neither
  // app shows its words any more; Ada's own stays.
  const takeDown = "@title='Take down…' or @aria-label='Take down…'";
  try {
    await owner.clickUnhovered(
      `(${containing("hello from Zoe")}/ancestor::*[.//button[${takeDown}]][1]//button[${takeDown}])[1]`,
      "Take down… on Zoe's message",
    );
    await both("take-down-question", windows);
    await pressConfirm(owner, "Take down", "take-down");
    await new Promise((resolve) => setTimeout(resolve, 3_000));
    const afterTakeDown = String(await owner.shown());
    const around = afterTakeDown.indexOf("hello from Zoe");
    log(`ada's screen after Take down: ${JSON.stringify(afterTakeDown.slice(Math.max(0, around - 200), around + 400))}`);
    // Both windows replace it with one line, as the watch tells them, with no
    // fresh read.
    for (const window of windows) {
      const shown = await window
        .waitFor(containing("This message was removed."), "the removed line", 30_000)
        .then(() => true, () => false);
      const dropped = await window
        .gone(containing("hello from Zoe"), "Zoe's words", 5_000)
        .then(() => true, () => false);
      if (!shown || !dropped) {
        log(`${window.who.name}: no removed line or Zoe's words still there; reading the channel again`);
        await window.click(button("Work"), "the Work tab");
        await window.click(button("Channels"), "the Channels tab");
        const afterRead = await window
          .waitFor(containing("This message was removed."), "the removed line after a fresh read", 15_000)
          .then(() => "shows", () => "does not show");
        throw new Error(`${window.who.name}: the removed line did not come by itself (after a fresh read it ${afterRead})`);
      }
      log(`${window.who.name}: shows "This message was removed." in place of Zoe's words`);
      if (rounds > 0) {
        const pressed = (await timesOf(owner)).takeDownAt;
        const removed = (await timesOf(window)).removedAt;
        log(`latency take-down → removed line in ${window.who.name}'s window: ${removed !== null && pressed !== null ? removed - pressed : "unmeasured"} ms`);
      }
      await window.waitFor(containing("hello from Ada"), "Ada's message");
    }
    await both("taken-down", windows);
  } catch (error) {
    // Recorded, and the run fails at its end; what comes after it is still
    // shown.
    unfinished.push(`take down: ${error.message}`);
    log(`take-down did not happen: ${error.message}`);
    await both("take-down-missing", windows);
  }

  // The same confirm row on Ada's own message: Delete, through the
  // team plugin's command.
  try {
    const own = "delete me";
    await owner.type(inPlans, `${own}\uE007`, "the composer");
    await owner.waitFor(containing(own), "Ada's message to delete");
    const remove = "@title='Delete' or @aria-label='Delete'";
    await owner.clickUnhovered(
      `(${containing(own)}/ancestor::*[.//button[${remove}]][1]//button[${remove}])[1]`,
      "Delete on Ada's own message",
    );
    await pressConfirm(owner, "Delete", "delete");
    await owner.waitFor(containing("This message was deleted."), "Ada's message deleted");
    await both("deleted-own", windows);
  } catch (error) {
    // Recorded, and the run fails at its end, as take-down's does.
    unfinished.push(`delete: ${error.message}`);
    log(`delete of Ada's own message did not happen: ${error.message}`);
  }

  // Latency: each message from Enter in one window to its node in the
  // other, measured in the pages, on the clock both share.
  if (rounds > 0) {
    const adaToZoe = await timeMessages(owner, joiner, rounds, 0);
    const zoeToAda = await timeMessages(joiner, owner, rounds, 1000);
    log(`latency ${summary("Ada → Zoe", adaToZoe.gaps)}; gaps ${JSON.stringify(adaToZoe.gaps)}`);
    log(`latency ${summary("Zoe → Ada", zoeToAda.gaps)}; gaps ${JSON.stringify(zoeToAda.gaps)}`);
    log(`latency ${summary("both ways", [...adaToZoe.gaps, ...zoeToAda.gaps])}`);
    fs.writeFileSync(path.join(evidence, "latency.json"), JSON.stringify({ adaToZoe, zoeToAda }, null, 2));
    await both("latency", windows);
  }

  // Remove: Ada removes Zoe in Settings → Workspaces.
  const zoesTeam = path.join(zoe.env.DURE_HOME, "team");
  const before = filesUnder(zoesTeam);
  log(`Zoe's team files before the removal: ${JSON.stringify(before)}`);
  // Without keys before, "no key left" after would prove nothing.
  if (!before.some((file) => file.startsWith("qa-keys/"))) throw new Error("Zoe's app holds no test key before the removal");
  await openSettings(owner);
  await owner.click(button("Workspaces"), "Workspaces");
  await both("settings", windows);
  await owner.click(`(${containing("Zoe")}/following::button[normalize-space(.)='Remove'])[1]`, "Remove Zoe");
  await owner.click(`//*[@data-slot='inline-confirm']//button[normalize-space(.)='Remove']`, "confirm the removal");
  await both("removed", windows);

  // Zoe's app finds her removed and keeps nothing of Harbor. What stays is
  // her home's own: the records' lock, and the watch cursor key her backend
  // keeps for whatever it hosts, made when its team host opened.
  const homesOwn = new Set(["organizations/.lock", "hosted/cursor-key"]);
  const deadline = Date.now() + STEP_MS;
  let left = filesUnder(zoesTeam);
  while (Date.now() < deadline) {
    left = filesUnder(zoesTeam);
    if (left.every((file) => homesOwn.has(file))) break;
    await new Promise((resolve) => setTimeout(resolve, 1_000));
  }
  log(`Zoe's team files after the removal: ${JSON.stringify(left)}`);
  await both("after-removal", windows);
  if (left.some((file) => file.startsWith("qa-keys/"))) throw new Error("a key of Zoe's is left");
  if (!left.every((file) => homesOwn.has(file))) throw new Error("something of Harbor is left");
  if (unfinished.length > 0) throw new Error(`everything else passed; not done: ${unfinished.join("; ")}`);
  log("passed");
} catch (error) {
  failed = error;
  log(`failed: ${error.message}`);
  for (const window of windows) {
    await window.shot("failed").catch(() => {});
    const shown = await window.shown().catch((reason) => `(unreadable: ${reason.message})`);
    fs.writeFileSync(path.join(evidence, `failed-${window.who.name}.txt`), String(shown));
    const markup = await window
      .call("POST", "/execute/sync", { script: "return document.body.outerHTML", args: [] })
      .catch((reason) => `(unreadable: ${reason.message})`);
    fs.writeFileSync(path.join(evidence, `failed-${window.who.name}.html`), String(markup));
    // What the app's own team commands answer now, as its windows ask them.
    const asked = await window
      .call("POST", "/execute/async", {
        script: `const done = arguments[arguments.length - 1];
          const ask = (command, args) => window.__TAURI_INTERNALS__.invoke("plugin:team|" + command, args)
            .then((value) => ({ command, args, value }), (error) => ({ command, args, error: String(error && (error.code || error.message) || error) }));
          ask("workspaces").then(async (listed) => {
            const ids = Array.isArray(listed.value) ? listed.value.map((each) => each.id || each.organization).filter(Boolean) : [];
            const people = await Promise.all(ids.map((organization) => ask("people", { organization })));
            done(JSON.stringify([listed, ...people]));
          }, (error) => done("error " + error));`,
        args: [],
      })
      .catch((reason) => `(unreadable: ${reason.message})`);
    fs.writeFileSync(path.join(evidence, `failed-${window.who.name}-team.json`), String(asked));
  }
} finally {
  for (const window of windows) await window.close();
  for (const who of [ada, zoe]) await stopBackend(who).catch((error) => log(`${who.name}: ${error.message}`));
  relay.stop();
  // Anything still running may still write there, so its root stays too.
  if (stopLeftovers() > 0 || failed) {
    log(`kept this run's root: ${runRoot}`);
  } else {
    try {
      fs.rmSync(runRoot, { recursive: true, force: true });
    } catch (error) {
      log(`could not remove this run's root ${runRoot}: ${error.message}`);
    }
  }
}
if (failed) process.exit(1);
