// Work → invite one guest → ask the owner's agent. The apps and their
// backends, the relay and Codex are real. A loopback model answers Codex.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import fs from "node:fs";
import { createServer } from "node:http";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { promisify } from "node:util";
import { replyCodexResponse } from "./codex-responses-reply.mjs";
import { button, buttonContaining, containing, field } from "./team-two-app-selectors.mjs";

const agent = "private-notebook";
const privatePrompt = "Check my private notes.";
const privateReply = "Private notes for Ada only.";
const question = "Which color ships?";
const answer = "The blue one ships.";
const followUp = "What about next month?";
const card = "//*[@data-slot='work-teammate-question']";
const row = `//button[.//*[@data-slot='work-row-name' and normalize-space(.)='${agent}']]`;
const composer = "//textarea[@placeholder='Message #Nova' or @placeholder='Message Nova']";
const thread = "//textarea[@placeholder='Reply']";

// Check what reached the model, including the attribution. A stale user
// message in the conversation must never be enough to earn the answer.
async function localModel() {
  const state = { requests: 0, quoted: 0 };
  const server = createServer(async (request, response) => {
    request.setEncoding("utf8");
    let body = "";
    for await (const part of request) body += part;
    let prompt;
    try {
      const user = JSON.parse(body).input.findLast((message) => message.role === "user");
      prompt = user.content.map((part) => part.text).join("\n");
    } catch {
      response.writeHead(400).end();
      return;
    }
    // Dure's inbox can add its own quote before each line.
    const attributed = prompt.indexOf("> From: Zoe");
    const quoted = attributed >= 0 && prompt.indexOf(`> ${question}`, attributed) > attributed;
    if (quoted) state.quoted++;
    const text = quoted ? answer : prompt.includes(privatePrompt) ? privateReply : "Unexpected prompt.";
    const id = ++state.requests;
    replyCodexResponse(response, {
      id: `item-${id}`, type: "message", role: "assistant", content: [{ type: "output_text", text }],
    }, `response-${id}`);
  });
  await new Promise((resolve, reject) => server.once("error", reject).listen(0, "127.0.0.1", resolve));
  return { state, port: server.address().port, close: () => server.close() };
}

function useLocalModel(who, port, cwd) {
  // Neither the CLI nor the provider may pick up someone else's account.
  const { HOME, PATH, DISPLAY, XAUTHORITY } = who.env;
  const codexHome = path.join(HOME, ".codex");
  who.env = {
    PATH, HOME, DISPLAY, XAUTHORITY, LANG: "C.UTF-8", CODEX_HOME: codexHome,
    ...Object.fromEntries(Object.entries(who.env).filter(([key]) =>
      /^(?:XDG_|WEBKIT_)/u.test(key) ||
      ["DURE_HOME", "HMUX_DISCOVERY_ROOT", "DURE_QA_TEAM_LINK", "DURE_TEAM_QA_KEYS"].includes(key))),
  };
  fs.mkdirSync(codexHome, { mode: 0o700 });
  fs.writeFileSync(path.join(codexHome, "config.toml"), [
    'model_provider = "stand-in"', "check_for_update_on_startup = false",
    "[model_providers.stand-in]", 'name = "Stand-in"', `base_url = "http://127.0.0.1:${port}/v1"`,
    'wire_api = "responses"', "requires_openai_auth = false", "[analytics]", "enabled = false",
    `[projects.${JSON.stringify(cwd)}]`, 'trust_level = "trusted"', "",
  ].join("\n"));
}

export async function teammateRun({ owner, joiner, switches, log, both, backendOf, stopBackend }) {
  const ada = owner.who;
  const zoe = joiner.who;
  const picture = (name) => both(name, [owner, joiner]);
  const cwd = path.join(ada.home, "garden");
  fs.mkdirSync(cwd);
  const model = await localModel();
  try {
    useLocalModel(ada, model.port, cwd);
  } catch (error) {
    model.close();
    throw error;
  }

  async function invite() {
    await switches.start(owner);
    const run = (program, ...args) => promisify(execFile)(program, args, { cwd, env: ada.env, timeout: 60_000 });
    const cli = path.join(ada.env.XDG_DATA_HOME, "hebbian-ide-cli/current/bin/dure");
    log(`Ada's provider: ${(await run("codex", "--version")).stdout.trim()}`);
    await run("git", "init", "-q");
    await run(cli, "projects", "register", "garden", "--path", cwd);
    await run(cli, "run", "--project", "garden", "--provider", "codex", "--runtime", "chat",
      "--name", agent, privatePrompt);
    if (!await owner.find(`${button("Work")}[@aria-expanded='true']`)) await owner.click(button("Work"), "Work");
    await owner.click(row, "Ada's agent");
    await owner.waitFor(`${containing(privateReply)}[not(ancestor::button)]`, "the agent's private reply");
    assert.ok(model.state.requests, "Codex did not ask the local model");
    // The chat transcript is visible first. The agent menu belongs to
    // the direct conversation that takes its place.
    await owner.waitFor(button("Show its work"), "the direct conversation");
    await owner.click(`//h1//button[contains(., '${agent}')]`, "the agent menu");
    await owner.click(button("Let someone ask this agent…"), "Let someone ask this agent…");
    // Erase the prefilled private name. WebKit's clear command alone can
    // leave a controlled input unchanged.
    const name = field("Agent name your teammate sees");
    await owner.type(name, `\uE010${"\uE003".repeat(agent.length)}Nova`, "the public name");
    assert.equal(await owner.value(name), "Nova", "the link would reveal the private name");
    await owner.type(field("Your name"), "Ada", "Ada's name");
    await picture("create-filled");
    await owner.click(button("Create link"), "Create link");
  }

  async function reconnect() {
    const before = backendOf(zoe);
    await joiner.close();
    await stopBackend(zoe);
    await joiner.start();
    await joiner.waitFor(containing(question), "the question after a reconnect");
    const after = backendOf(zoe);
    assert.ok(before && after && before.pid !== after.pid, "Zoe's backend did not restart");
    log(`Zoe reconnected with a new app and backend (${before.pid} → ${after.pid})`);
    await joiner.click(buttonContaining("1 reply"), "the answer thread");
    await joiner.waitFor(containing(answer), "the answer in the thread");
    await joiner.waitFor(containing("Answer from my agent Nova"), "the public name on the answer");
    const shown = await joiner.shown();
    assert.ok(![agent, privateReply, privatePrompt].some((words) => shown.includes(words)), "Zoe saw Ada's private details");
    await picture("reconnected");
  }

  async function exchange() {
    if (!await joiner.find(composer)) await joiner.click(buttonContaining("Nova"), "Nova");
    const before = model.state.requests;
    await joiner.type(composer, `${question}\uE007`, "Zoe's question");
    await owner.waitFor(`${row}[contains(., 'A question for you')]`, "the question on the agent's Work row");
    await owner.waitFor(`${card}[contains(., '${question}')]`, "Zoe's question at the agent");
    await picture("question");
    // The question's controls only accept a fresh press after settling.
    await delay(600);
    assert.equal(model.state.requests, before, "the question reached the model before Ask");
    assert.equal(model.state.quoted, 0);
    await owner.click(button("Ask Nova"), "Ask Nova");
    assert.ok(await owner.value(`${card}//textarea`, "the agent's proposed answer") === answer,
      "the proposed answer did not match the model's reply");
    assert.equal(model.state.quoted, 1, "the model did not receive one question quoted with Zoe's name");
    log("Codex asked the model once with the quoted name and question. Ada has the proposed answer.");
    await picture("review");
    await delay(600);
    assert.ok(!await joiner.find(buttonContaining("1 reply")), "the answer escaped before Send");
    await owner.click(button("Send to Zoe"), "Send to Zoe");
    await joiner.waitFor(buttonContaining("1 reply"), "a reply to Zoe's question");
    await owner.gone(card, "the answered question");
    await picture("sent");
    await reconnect();
    await joiner.type(thread, `${followUp}\uE007`, "Zoe's follow-up in the thread");
    await owner.waitFor(`${card}[contains(., '${followUp}') and contains(., 'In reply to “${question}”')]`,
      "the follow-up and the question it follows");
    await owner.waitFor(button("Ask Nova"), "Ask on the open follow-up");
    assert.equal(model.state.requests, before + 1, "a second request reached the model without another Ask");
    await picture("follow-up");
  }

  async function endAccess() {
    await owner.click(button("End access for Zoe"), "End access with the follow-up open");
    await owner.gone(button("End access for Zoe"), "Zoe's access");
    await owner.gone(card, "the open follow-up");
    await joiner.gone(thread, "the private thread");
    await joiner.gone(containing(question), "the private conversation");
  }

  return { workspace: "Ask Nova through Ada", invite, exchange, endAccess, stop: model.close };
}
