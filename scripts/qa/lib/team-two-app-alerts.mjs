// #1631: team chat alerts in the run with two real apps
// (team-two-app-driver.mjs, with DURE_QA_ALERTS=1). Zoe's app runs on a
// session bus whose Notify calls are logged (team-two-app-notify-session.sh),
// and each step says which notifications it must bring, by what each says:
// - a mention and a direct message while Zoe is elsewhere in Dure: one each;
// - four direct messages while her app is asleep: one summary;
// - a direct message in the conversation she looks at: none, while a mention
//   elsewhere still alerts;
// - an edit and a deletion of messages that alerted: no new alert, and each
//   one's notification is closed on the notification server that showed it
//   (#1937);
// - after the host restarts, and after the relay drops: nothing again, then
//   one for the next message;
// - team chat off, a direct message and a mention meanwhile, on again: none;
// - with Zoe's main window closed: still one, from her torn-out window;
// - what came while her app was closed: one notification as it starts again,
//   and none on a start with nothing new, then one for the next message;
// - a mention in a thread reply while her app was closed: one as it starts,
//   and the conversation's unread count holds it (#1938).
// Before a restart it waits as long as an alert may still be held, so a copy
// would be counted.
// Zoe's app is left on the plans channel, as the run's next steps expect.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { startLocalRelay } from "./phone-hub-harness.mjs";
import { button, containing, inPlans } from "./team-two-app-selectors.mjs";

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** The steps, over the run's own windows, people, log, backends and relay. */
export function teamChatAlerts({ log, evidence, owner, joiner, ada, zoe, backendOf, stopBackend, relay, relayBinary, switches }) {
  const notifyLog = () => path.join(joiner.notify, "notify.log");
  /** Every message logged on Zoe's session bus since it began, as
   * dbus-monitor printed it: its kind, header fields, strings and numbers. */
  const messages = () => {
    const text = fs.existsSync(notifyLog()) ? fs.readFileSync(notifyLog(), "utf8") : "";
    return text.split(/\n(?=(?:method call|method return|signal|error) )/).map((block) => {
      const header = block.split("\n", 1)[0];
      const field = (name) => (header.match(new RegExp(`\\b${name}=([^ ;]+)`)) || [])[1];
      return {
        kind: (header.match(/^(method call|method return|signal|error) /) || [])[1],
        member: field("member"),
        sender: field("sender"),
        destination: field("destination"),
        serial: field("serial"),
        replySerial: field("reply_serial"),
        strings: [...block.matchAll(/^\s+string "((?:[^"\\]|\\.)*)"\s*$/gm)].map((found) => found[1]),
        numbers: [...block.matchAll(/^\s+uint32 (\d+)\s*$/gm)].map((found) => Number(found[1])),
      };
    });
  };
  /** Every Notify call Zoe's app made since its session bus began, with the
   * id the server that showed it answered, and that server's bus name. */
  const notifications = () => {
    const all = messages();
    return all
      .filter((message) => message.kind === "method call" && message.member === "Notify")
      .map((call) => {
        const answer = all.find(
          (message) => message.kind === "method return" && message.destination === call.sender && message.replySerial === call.serial,
        );
        return { app: call.strings[0], summary: call.strings[2], body: call.strings[3], id: answer?.numbers[0], server: answer?.sender };
      });
  };
  let counted = 0;
  const results = [];
  /** Waits for one new notification per entry of `bodies`, each saying what
   * its entry says, then a while more, so a second copy would be counted
   * too. */
  async function expectAlerts(bodies, what, ms = 30_000) {
    const deadline = Date.now() + ms;
    while (notifications().length < counted + bodies.length && Date.now() < deadline) await sleep(250);
    await sleep(3_000);
    const all = notifications();
    const fresh = all.slice(counted);
    counted = all.length;
    log(`alerts: ${what}: ${fresh.length} new ${JSON.stringify(fresh)}`);
    results.push({ what, expected: bodies, got: fresh });
    if (fresh.length !== bodies.length) throw new Error(`${what}: expected ${bodies.length} alert(s), got ${fresh.length}`);
    fresh.forEach((notice, index) => {
      if (!String(notice.body).includes(bodies[index])) {
        throw new Error(`${what}: expected one saying ${JSON.stringify(bodies[index])}, got ${JSON.stringify(notice)}`);
      }
    });
    return fresh;
  }
  /** No notification for `ms`. */
  async function expectQuiet(what, ms = 8_000) {
    await sleep(ms);
    return expectAlerts([], what, 0);
  }
  /** Waits until the newest notification saying `text` is withdrawn after
   * the bus logged `since` messages: Zoe's app then asks the server that
   * showed it to close it by the id it answered, and that server says it
   * closed it for that call (reason 3). One closed before, as it was shown,
   * does not count. */
  async function expectWithdrawn(text, since, what, ms = 30_000) {
    const deadline = Date.now() + ms;
    for (;;) {
      const shown = notifications().filter((notice) => String(notice.body).includes(text));
      const notice = shown[shown.length - 1];
      const all = messages().slice(since);
      const of = (message, member) =>
        notice?.id !== undefined && message.member === member && message.numbers[0] === notice.id;
      const asked = all.some((message) => message.kind === "method call" && of(message, "CloseNotification") && message.destination === notice.server);
      const closed = all.some((message) => message.kind === "signal" && of(message, "NotificationClosed") && message.sender === notice.server && message.numbers[1] === 3);
      if (asked && closed) {
        log(`alerts: ${what}: withdrawn ${JSON.stringify(notice)}`);
        results.push({ what, withdrawn: notice });
        return;
      }
      if (Date.now() > deadline) throw new Error(`${what}: not withdrawn (${JSON.stringify({ notice, asked, closed })})`);
      await sleep(250);
    }
  }
  /** As long as an alert may still wait before it goes: its author's name
   * (10 s), then a burst gathering (up to 6 s). A copy would come by then. */
  const HELD_MS = 18_000;

  /** A person's app process, by its DURE_HOME. */
  function appPidOf(who) {
    for (const pid of fs.readdirSync("/proc").filter((name) => /^\d+$/.test(name))) {
      try {
        const command = fs.readFileSync(`/proc/${pid}/cmdline`, "utf8").split("\0");
        if (!command[0] || !command[0].endsWith("dure-desktop")) continue;
        const environment = fs.readFileSync(`/proc/${pid}/environ`, "utf8").split("\0");
        if (environment.includes(`DURE_HOME=${who.env.DURE_HOME}`)) return Number(pid);
      } catch {
        // not this one
      }
    }
    return undefined;
  }
  /** The visible X windows of a person's app. */
  function appWindowsOf(who) {
    const pid = appPidOf(who);
    if (!pid) return [];
    try {
      return execFileSync("xdotool", ["search", "--onlyvisible", "--pid", String(pid)], { encoding: "utf8", timeout: 10_000 })
        .trim()
        .split("\n")
        .filter(Boolean);
    } catch {
      return [];
    }
  }
  /** Brings a person's newest window to the front, as a person clicks it. */
  function activate(who) {
    const ids = appWindowsOf(who);
    const id = ids[ids.length - 1];
    if (!id) return log(`${who.name}: no window to bring to the front`);
    try {
      execFileSync("xdotool", ["windowactivate", "--sync", id], { timeout: 10_000 });
    } catch (error) {
      log(`${who.name}: windowactivate ${id} failed: ${error.message}`);
    }
  }
  /** The whole display, notifications included. */
  const displayShot = (name) => {
    try {
      execFileSync("import", ["-window", "root", path.join(evidence, `alerts-${name}.png`)]);
    } catch (error) {
      log(`display shot ${name} failed: ${error.message}`);
    }
  };
  /** Clears what Zoe's notification daemon drew: its loop starts it again. */
  async function clearDrawn() {
    const pid = Number(fs.readFileSync(path.join(joiner.notify, "dunst.pid"), "utf8").trim());
    if (pid > 1) {
      try {
        process.kill(pid, "SIGTERM");
      } catch (error) {
        if (error.code !== "ESRCH") throw error;
      }
    }
    await sleep(1_200);
  }
  /** Runs `work` while Zoe's app is stopped, as a computer asleep. */
  async function asleepWhile(work, ms = 15_000) {
    const pid = appPidOf(zoe);
    if (!pid) throw new Error("zoe: no app process to put to sleep");
    process.kill(pid, "SIGSTOP");
    try {
      await work();
      await sleep(ms);
    } finally {
      process.kill(pid, "SIGCONT");
    }
  }
  /** Quits Zoe's app, and waits until it is gone. */
  async function quitZoe(what) {
    await joiner.close();
    const goneBy = Date.now() + 30_000;
    while (appPidOf(zoe) && Date.now() < goneBy) await sleep(500);
    const left = appPidOf(zoe);
    if (left) {
      // A window torn out keeps it running once main is closed.
      process.kill(left, "SIGTERM");
      while (appPidOf(zoe) && Date.now() < goneBy + 15_000) await sleep(500);
    }
    if (appPidOf(zoe)) throw new Error(`zoe: the app did not quit (${what})`);
    log(`zoe: the app quit (${what})`);
  }
  /** Starts Zoe's app again: a new session bus, so a new Notify log. */
  async function startZoe(what) {
    await joiner.start();
    counted = 0;
    log(`zoe: the app started again (${what})`);
  }

  /** What a person's app's own team commands answer, with no key pressed in
   * any window. */
  async function appCommand(window, who, script, args) {
    const answer = await window.call("POST", "/execute/async", {
      script: `const done = arguments[arguments.length - 1];
        const args = arguments;
        const invoke = window.__TAURI_INTERNALS__.invoke;
        const team = async () => {
          const listed = await invoke("plugin:team|workspaces");
          const organization = listed[0].id;
          const read = await invoke("plugin:team|query", { organization, query: { read: "conversations", limit: 100 } });
          const conversations = read.read.with.items.map((each) => each.conversation);
          const people = await invoke("plugin:team|people", { organization });
          const everyone = Array.isArray(people) ? people : people.people;
          // The message an edit or a deletion is of goes beside the command, as
          // the app's own client sends it (src/lib/ipc/teamClient.ts).
          const command = (change, target) => invoke("plugin:team|command", { organization, command: change, ...(target ? { target } : {}) });
          return { organization, conversations, everyone, command };
        };
        (async () => { ${script} })().then((value) => done(JSON.stringify(value)), (error) => done("error " + JSON.stringify(error && (error.code || error.message) || error)));`,
      args,
    });
    if (String(answer).startsWith("error")) throw new Error(`${who}: ${answer}`);
    return JSON.parse(answer);
  }
  const adaCommand = (script, args) => appCommand(owner, "ada", script, args);
  /** Ada posts to the direct conversation or to plans, naming Zoe there, and
   * gets back where each went. Under `root`, one she sent, each is a reply
   * in its thread. */
  async function adaPosts(where, bodies, root) {
    const sent = await adaCommand(
      `const [where, bodies, root] = args;
        const { conversations, everyone, command } = await team();
        const ada = everyone.find((each) => each.handle === "ada").principal;
        const target = where === "dm" ? conversations.find((each) => each.kind === "dm") : conversations.find((each) => each.name === "plans");
        const mentions = where === "plans" ? everyone.filter((each) => each.handle === "zoe").map((each) => each.principal) : [];
        // A reply names the root it answers beside the command, as the app's
        // own client sends it (src/lib/ipc/teamClient.ts).
        const thread = root ? { thread: root.seq } : {};
        const under = root ? { author: root.author, clientId: root.clientId } : undefined;
        const sent = [];
        for (const body of bodies) {
          const clientId = crypto.randomUUID();
          const reply = await command({ do: "post", conversation: target.id, ...thread, body: where === "plans" ? "@zoe " + body : body, mentions, clientId }, under);
          const seq = Number((JSON.stringify(reply).match(/"seq":(\\d+)/) || [])[1]);
          sent.push({ conversation: target.id, seq, clientId, author: ada, reply });
        }
        return sent;`,
      [where, bodies, root],
    );
    log(`ada: posted to ${where}${root ? ` under ${root.seq}` : ""}: ${JSON.stringify(sent.map(({ seq }) => seq))}`);
    return sent;
  }
  /** What Zoe's app lists for the conversation named `name`: what she has not
   * read there, and how many of those name her. */
  async function zoeListed(name) {
    const listed = await appCommand(
      joiner,
      "zoe",
      `const [name] = args;
        const { organization } = await team();
        const read = await invoke("plugin:team|query", { organization, query: { read: "conversations", limit: 100 } });
        const item = read.read.with.items.find((each) => each.conversation.name === name);
        return { unread: item.unread, mentions: item.mentions, lastSeq: item.conversation.lastSeq };`,
      [name],
    );
    log(`zoe: lists ${name} as ${JSON.stringify(listed)}`);
    return listed;
  }
  /** Ada edits or deletes one of her messages. */
  async function adaChanges(message, change) {
    const answer = await adaCommand(
      `const [message, change] = args;
        const { command } = await team();
        const target = { author: message.author, clientId: message.clientId };
        return command(change === "delete"
          ? { do: "delete", conversation: message.conversation, seq: message.seq }
          : { do: "edit", conversation: message.conversation, seq: message.seq, body: change }, target);`,
      [message, change],
    );
    log(`ada: ${change === "delete" ? "deleted" : "edited"} ${message.seq}: ${JSON.stringify(answer)}`);
  }
  /** Ada's first direct message to Zoe, through her window: it makes the
   * conversation. */
  async function firstDirectMessage(text) {
    const opened = await owner.call("POST", "/execute/sync", {
      script: `const trigger = document.querySelector('button[aria-label="Start a direct message"]');
        if (!trigger) return "no trigger";
        trigger.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }));
        return trigger.getAttribute("aria-expanded");`,
      args: [],
    });
    log(`ada: pressed Start a direct message (${opened})`);
    await owner.clickUnhovered(`//*[@role='menuitem'][contains(normalize-space(.), 'Zoe')]`, "Zoe");
    const composer = `//textarea[@placeholder='Message Zoe']`;
    await owner.waitFor(composer, "Ada's direct conversation with Zoe");
    await owner.type(composer, `${text}`, "the composer");
  }
  const row = (words) =>
    `//*[(self::button or self::a or @role='button' or @role='option' or @role='treeitem')][contains(normalize-space(.), ${JSON.stringify(words)})]`;

  /** Zoe away from any conversation: in Work, her window in front. */
  async function zoeInWork() {
    await joiner.click(button("Work"), "Work");
    activate(zoe);
    await clearDrawn();
  }

  let relayAgain;

  async function run() {
    counted = notifications().length;
    await zoeInWork();

    // Slice 1: a mention and a direct message while Zoe is elsewhere.
    await adaPosts("plans", ["can you check the plan before noon?"]);
    await expectAlerts(["can you check the plan before noon?"], "a mention in plans while Zoe is in Work");
    displayShot("mention");
    await clearDrawn();
    await firstDirectMessage("Lunch at noon? I booked the usual place.");
    await expectAlerts(["Lunch at noon?"], "a direct message while Zoe is in Work");
    displayShot("direct");
    // Slice 3: the Channels tab counts what waits for her.
    await joiner.shot("alerts-rail-unread");

    // Away for a while: four come while her app is asleep, and it hears of
    // them together as it wakes.
    await clearDrawn();
    await asleepWhile(() => adaPosts("dm", ["The deck is in the shared folder", "Slide 4 has the new numbers", "Ping me if anything looks off", "Thanks!"]));
    await expectAlerts(["Thanks!\n3 more"], "four direct messages while Zoe's app was asleep, as one summary", 90_000);
    displayShot("summary");

    // Looking at the conversation: nothing; a mention elsewhere still alerts.
    await joiner.click(button("Channels"), "Channels");
    await joiner.click(row("Ada"), "the direct conversation with Ada");
    activate(zoe);
    await clearDrawn();
    await sleep(1_500);
    await adaPosts("dm", ["are you there?"]);
    await joiner.waitFor(containing("are you there?"), "the new message in Zoe's open conversation");
    await expectQuiet("a direct message while Zoe looks at that conversation");
    await adaPosts("plans", ["one more thing on the plan"]);
    await expectAlerts(["one more thing on the plan"], "a mention in plans while Zoe looks at the direct conversation");

    // Slice 5: what alerted is edited or deleted. Its notification is
    // withdrawn, with no new alert, and the next message still alerts.
    await zoeInWork();
    const [edited] = await adaPosts("dm", ["The meeting is at 3"]);
    await expectAlerts(["The meeting is at 3"], "a direct message, before Ada edits it");
    const beforeEdit = messages().length;
    await adaChanges(edited, "The meeting is at 4");
    await expectWithdrawn("The meeting is at 3", beforeEdit, "its edit");
    await expectQuiet("its edit", HELD_MS);
    // In the direct conversation: the run's own deletion is in plans, later.
    const [deleted] = await adaPosts("dm", ["a message Ada takes back"]);
    await expectAlerts(["a message Ada takes back"], "a direct message, before Ada deletes it");
    displayShot("before-withdrawal");
    const beforeDeletion = messages().length;
    await adaChanges(deleted, "delete");
    await expectWithdrawn("a message Ada takes back", beforeDeletion, "its deletion");
    displayShot("withdrawn");
    await expectQuiet("its deletion", HELD_MS);
    const withdrawn = await joiner.call("POST", "/execute/async", {
      script: `const done = arguments[arguments.length - 1];
        window.__TAURI_INTERNALS__.invoke("notification_withdraw", { eventIds: ["team:qa"] })
          .then((receipt) => done(JSON.stringify(receipt)), (error) => done("error " + error));`,
      args: [],
    });
    log(`zoe: notification_withdraw answers ${withdrawn}`);
    // The command is #1920's: an app without it fails here. An event that
    // never alerted withdraws nothing.
    if (String(withdrawn).startsWith("error")) throw new Error(`zoe: notification_withdraw failed: ${withdrawn}`);
    const receipt = JSON.parse(withdrawn);
    if (receipt.supported !== true || receipt.withdrawn !== 0) throw new Error(`withdraw should be supported here, with nothing taken: ${withdrawn}`);
    await adaPosts("dm", ["still alerting after an edit and a deletion?"]);
    await expectAlerts(["still alerting after an edit and a deletion?"], "the next direct message after an edit and a deletion");

    // A host restart: Zoe's watch comes back and tells nothing again.
    await clearDrawn();
    const hostBefore = backendOf(ada);
    await stopBackend(ada);
    const restartBy = Date.now() + 180_000;
    let hostAfter = backendOf(ada);
    while ((!hostAfter || hostAfter.pid === hostBefore?.pid) && Date.now() < restartBy) {
      await sleep(1_000);
      hostAfter = backendOf(ada);
    }
    if (!hostAfter || hostAfter.pid === hostBefore?.pid) throw new Error("Ada's app did not start its backend again");
    await expectQuiet("after Ada's backend (the host) restarted", 45_000);
    await adaPosts("dm", ["after the host restart"]);
    await expectAlerts(["after the host restart"], "a direct message after the host restart", 180_000);

    // A relay drop: both apps lose the relay and come back to it.
    const port = Number(relay.endpoint.split(":").pop());
    relay.stop();
    await sleep(8_000);
    relayAgain = await startLocalRelay({ relayBinary, port });
    log(`relay started again on ${relayAgain.endpoint}`);
    await expectQuiet("after the relay came back", 45_000);
    await adaPosts("dm", ["after the relay came back"]);
    await expectAlerts(["after the relay came back"], "a direct message after the relay came back", 240_000);

    // Team chat off in Zoe's app, written to meanwhile, then on again:
    // nothing from meanwhile alerts (#1853). Off shows on the Channels tab.
    await joiner.click(button("Channels"), "Channels");
    await switches.openWorkspaces(joiner);
    await joiner.click(switches.teamChat(true), "Team chat");
    await joiner.waitFor(switches.teamChat(false), "team chat, off");
    await switches.closeSettings(joiner);
    await switches.showsOff(joiner);
    await adaPosts("dm", ["written while Zoe was off"]);
    await adaPosts("plans", ["a mention while Zoe was off"]);
    await joiner.click(button("Turn on"), "Turn on");
    // Ada's window in front: Zoe looks at no conversation of hers, so only
    // the rule keeps it quiet.
    activate(ada);
    await joiner.gone(containing("Team chat is off"), "that team chat is off");
    await expectQuiet("team chat on again after a direct message and a mention meanwhile", 30_000);
    await zoeInWork();
    await adaPosts("dm", ["and now that you are back"]);
    await expectAlerts(["and now that you are back"], "a direct message once team chat is on again");

    // The main window closed, a torn-out window open: the alert still comes.
    await zoeInWork();
    const opened = await joiner.call("POST", "/execute/async", {
      script: `const done = arguments[arguments.length - 1];
        const readState = async () => {
          try {
            const snap = await window.__TAURI_INTERNALS__.invoke("client_storage_load_all");
            if (snap && Array.isArray(snap.entries)) {
              const meta = snap.entries.find((e) => e.key === "agent-ide:v2:meta");
              const raw = snap.entries.find((e) => e.key === "agent-ide");
              if (meta) return (JSON.parse(meta.value).state) || {};
              if (raw) return (JSON.parse(raw.value).state) || {};
            }
          } catch {}
          return (JSON.parse(localStorage.getItem("agent-ide") || "{}").state) || {};
        };
        readState().then((state) => {
          const desktop = state.activeSpaceId || (state.spaces && state.spaces[0] && state.spaces[0].id) || "qa";
          return window.__TAURI_INTERNALS__.invoke("open_desktop_window", { desktopId: desktop, title: "Dure" })
            .then(() => "opened on " + desktop);
        }).then(done, (error) => done("error " + error));`,
      args: [],
    });
    log(`zoe: second window: ${opened}`);
    if (String(opened).startsWith("error")) throw new Error(`zoe: no second window: ${opened}`);
    await sleep(15_000);
    const before = appWindowsOf(zoe);
    await joiner
      .call("POST", "/execute/async", {
        script: `const done = arguments[arguments.length - 1];
          window.__TAURI_INTERNALS__.invoke("plugin:window|close", { label: "main" }).then(() => done("closed"), (error) => done("error " + error));`,
        args: [],
      })
      .then((answer) => log(`zoe: close main: ${answer}`), (error) => log(`zoe: close main: ${error.message}`));
    await sleep(8_000);
    const after = appWindowsOf(zoe);
    log(`zoe: windows ${before.join(",")} before closing main, ${after.join(",")} after`);
    if (after.length === 0 || after.length >= before.length) throw new Error("zoe: main did not close, or no window is left");
    await clearDrawn();
    await adaPosts("dm", ["still there with main closed?"]);
    await expectAlerts(["still there with main closed?"], "a direct message with Zoe's main window closed");
    displayShot("main-closed");
    await expectQuiet("no copy of it", HELD_MS);
    // Its session was main's.
    joiner.session = undefined;

    // Slice 4: what came while Zoe's app was closed alerts once as it starts,
    // and nothing on a start with nothing new.
    await quitZoe("before Ada writes");
    await adaPosts("dm", ["Moved our sync to 3pm", "The doc is updated too"]);
    await adaPosts("plans", ["the plan needs your sign-off"]);
    await sleep(3_000);
    await startZoe("after Ada wrote");
    await expectAlerts(["3 new messages in 2 conversations"], "two direct messages and a mention while Zoe's app was closed, as one notification", 180_000);
    displayShot("catch-up");
    await expectQuiet("no copy of it", HELD_MS);
    await quitZoe("with nothing new");
    await startZoe("with nothing new");
    await joiner.waitFor(button("Channels"), "the Channels tab after the second start", 120_000);
    await expectQuiet("a second start with nothing new", 45_000);
    // Watching again by now, and nothing late: the next one alone comes.
    await zoeInWork();
    await adaPosts("dm", ["one more after the second start"]);
    await expectAlerts(["one more after the second start"], "a direct message after the second start", 180_000);

    // #1938: a mention in a thread reply that came while Zoe's app was
    // closed alerts once as it starts, as itself, and what she has not read
    // in plans counts it.
    const [root] = await adaPosts("plans", ["who takes the launch notes?"]);
    await expectAlerts(["who takes the launch notes?"], "a mention in plans that a thread begins with");
    await expectQuiet("no copy of it", HELD_MS);
    const unreadBefore = await zoeListed("plans");
    await quitZoe("before Ada replies in a thread");
    await adaPosts("plans", ["could you take them this time?"], root);
    await sleep(3_000);
    await startZoe("after Ada replied in a thread");
    await expectAlerts(["could you take them this time?"], "a mention in a thread reply while Zoe's app was closed, as one notification", 180_000);
    displayShot("catch-up-thread");
    await expectQuiet("no copy of it", HELD_MS);
    const unreadAfter = await zoeListed("plans");
    if (unreadAfter.unread !== unreadBefore.unread + 1 || unreadAfter.mentions !== unreadBefore.mentions + 1) {
      throw new Error(`zoe: plans should count the reply: ${JSON.stringify({ unreadBefore, unreadAfter })}`);
    }
    await joiner.shot("alerts-rail-unread-thread");

    // Back where the run goes on: both on the plans channel. A click on the
    // Channels tab while it is open would fold the sidebar.
    for (const window of [owner, joiner]) {
      if (await window.find(inPlans).catch(() => undefined)) continue;
      if (!(await window.find(row("plans")).catch(() => undefined))) await window.click(button("Channels"), "Channels");
      await window.click(row("plans"), "plans");
      await window.waitFor(inPlans, "the plans channel");
    }
    fs.writeFileSync(path.join(evidence, "alerts.json"), JSON.stringify({ results }, null, 2));
  }

  /** The relay this phase started in place of the run's, if it did. */
  const stop = () => relayAgain?.stop();

  return { run, stop };
}
