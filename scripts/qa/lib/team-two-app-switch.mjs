// Team chat's switch in the run with two real apps (team-two-app-driver.mjs):
// turning it on as a person does, what shows while it is off, and turning it
// off and on again on both sides.
import { button, buttonContaining, containing, inPlans } from "./team-two-app-selectors.mjs";

/** The steps, over the run's own log, pictures and backends. */
export function teamChatSwitch({ log, both, backendOf, stopBackend, stepMs }) {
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
    const deadline = Date.now() + stepMs;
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
    if (words && await window.find(buttonContaining(words)).catch(() => undefined)) {
      throw new Error(`${window.who.name}: "${words}" is offered while team chat is off`);
    }
    await window.shot("team-chat-off");
    await window.click(teamChat(false), "Team chat");
    await window.waitFor(teamChat(true), "team chat, on");
    if (words) await window.click(buttonContaining(words), words);
    else await closeSettings(window);
  }

  /** What the Channels tab shows while team chat is off: that it is, with the
   * workspace by its name and never by an id, and nothing of its channels. The
   * window is on that tab, and turning it off leaves it there. */
  async function showsOff(window) {
    await window.waitFor(containing("Team chat is off"), "Team chat is off");
    // Read from the window's text: WebDriver does not count the workspace's
    // header, which may be cut short, as displayed.
    const deadline = Date.now() + stepMs;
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

  return { openSettings, start, offAndOnAgain, openWorkspaces, closeSettings, showsOff, teamChat };
}
