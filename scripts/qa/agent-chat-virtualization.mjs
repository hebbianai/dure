import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { chromium, webkit, expect } from "@playwright/test";
import tailwind from "@tailwindcss/vite";
import { createServer } from "vite";

const root = fileURLToPath(new URL("../../", import.meta.url));
const fixture = `
import React, { useState } from "react";
import { createRoot } from "react-dom/client";
import { AgentChatSurface } from "@/components/agents/chat/AgentChatSurface";
import { AgentChatVirtualTimeline } from "@/components/agents/chat/AgentChatVirtualTimeline";
import { AgentPendingRequestCard } from "@/components/agents/chat/AgentPendingRequestCard";
import "/src/index.css";
const small = new URLSearchParams(location.search).has("small");
const longList = new URLSearchParams(location.search).has("long-list");
const row = (n) => ({
  cursor: { epoch: "qa", sequence: n },
  item: { itemId: "item-" + n, turnId: "turn-" + Math.floor(n / 10),
    clientMessageId: "message-" + Math.floor(n / 10), providerMessageId: null,
    createdAtMs: n, body: { type: "message", role: !small && !longList && n % 10 === 0 ? "user" : "assistant",
      markdown: "Message " + n + "\\n\\n" + (longList
        ? Array.from({ length: 2000 }, (_, i) => (i + 1) + ". List item **" + (i + 1) + "**").join("\\n")
        : small
        ? Array.from({ length: 20 }, (_, i) => "- List item " + i + " with **detail**").join("\\n")
        : "Variable height transcript content. ".repeat(1 + n % 12)) } }
});
// One turn's rows, each advancing the page's final cursor.
const turnRow = (sequence, body) => ({ cursor: { epoch: "qa", sequence },
  item: { itemId: "turn-row-" + sequence, turnId: "quick", clientMessageId: "quick", providerMessageId: null,
    createdAtMs: sequence, body } });
const advance = (p, body) => {
  const sequence = p.finalCursor.sequence + 1;
  return { ...p, rows: [...p.rows, turnRow(sequence, body)], finalCursor: { epoch: "qa", sequence } };
};
const page = {
  binding: { schemaVersion: 1, interactionSessionId: "qa", agentId: "qa", providerId: "codex",
    executionProfile: { kind: "provider_default" }, providerConversationRef: null,
    runtime: { runtimeGeneration: "qa", providerEpoch: "qa" }, timelineEpoch: "qa",
    bindingRevision: 1, historyComplete: true, createdAtMs: 1, updatedAtMs: 1 },
  rows: Array.from({ length: longList ? 1 : small ? 120 : 1000 }, (_, i) => row(i + 1000)),
  liveText: [], pendingRequests: [], activeTurn: null, latestFailure: null,
  finalCursor: { epoch: "qa", sequence: longList ? 1000 : small ? 1119 : 1999 }, hasMore: true
};
function Fixture() {
  const [value, setValue] = useState(page);
  const [loadingOlder, setLoadingOlder] = useState(false);
  const [activeTurn, setActiveTurn] = useState({ turnId: "active", clientMessageId: "active" });
  const noop = () => {};
  window.chatQa = {
    retained: () => value.rows.length,
    rewriteList: markdown => setValue(p => ({ ...p, rows: p.rows.map((r, i) => i === 0 ? { ...r, item: { ...r.item, body: { ...r.item.body, markdown } } } : r) })),
    prompt: () => {
      setActiveTurn({ turnId: "quick", clientMessageId: "quick" });
      setValue(p => advance(advance(p, { type: "lifecycle", state: "turn_started", detail: null }),
        { type: "message", role: "user", markdown: "A prompt the model refuses at once" }));
    },
    failTurn: () => {
      setActiveTurn(null);
      setValue(p => {
        const next = advance(p, { type: "lifecycle", state: "turn_failed", detail: "provider_error" });
        const sequence = next.finalCursor.sequence;
        return { ...next, latestFailure: { itemId: "turn-row-" + sequence, createdAtMs: sequence, reason: "provider_error", userInput: null } };
      });
    },
    append: () => setValue(p => ({ ...p, rows: [...p.rows, row(p.finalCursor.sequence + 1)],
      finalCursor: { ...p.finalCursor, sequence: p.finalCursor.sequence + 1 } })),
    stream: () => setValue(p => ({ ...p, liveText: [{ streamId: "live", itemId: "live",
      kind: "assistant", text: (p.liveText[0]?.text ?? "Live answer") + "\\n\\n" + "Streaming content. ".repeat(100),
      turnId: null, clientMessageId: null, providerMessageId: null, updatedAtMs: 1 }] })),
    pending: () => setValue({ ...page, hasMore: false, pendingRequests: [{ interactionSessionId: "qa", runtime: page.binding.runtime,
      request: { requestId: "question", kind: "question", turnId: null, clientMessageId: "client", createdAtMs: 1,
        payload: { toolName: "AskUserQuestion", input: { questions: [{ header: "Database", question: "Which database?", multiSelect: false,
          options: [{ label: "SQLite", description: "Local database" }, { label: "Postgres", description: "Server database" }] }] } } } }] }),
    disclosures: () => setValue({ ...page, hasMore: false, binding: { ...page.binding, timelineEpoch: "disclosures" },
      rows: page.rows.map((r, i) => i === 0 ? { ...r, item: { ...r.item, body: { type: "reasoning", text: "Retained reasoning" } } } : i === 1 ? { ...r, item: { ...r.item, body: { type: "tool", toolCallId: "qa-tool", name: "Bash", state: "completed", input: { command: "printf example" }, output: "Restored tool output" } } } : r) }),
    reset: () => setValue({ ...page, binding: { ...page.binding, timelineEpoch: "new-epoch" },
      rows: [row(1)], liveText: [] }),
    toolBurst: (count = 1000) => setValue({ ...page, hasMore: false,
      binding: { ...page.binding, timelineEpoch: "tool-burst" },
      rows: Array.from({ length: count }, (_, i) => ({ ...row(i + 1000),
        item: { ...row(i + 1000).item, turnId: "tools", clientMessageId: "tools",
          body: { type: "tool", toolCallId: "call-" + i, name: "Bash", state: "completed",
            input: { command: "tool-command-" + i }, output: "tool-output-" + i } } })),
      liveText: [], pendingRequests: [], finalCursor: { epoch: "qa", sequence: 999 + count } }),
    updateTool: (index, state, output) => setValue(p => {
      const previous = p.rows.find(r => r.item.body.type === "tool" && r.item.body.toolCallId === "call-" + index);
      const sequence = p.finalCursor.sequence + 1;
      return { ...p, rows: [...p.rows, { ...previous, cursor: { epoch: "qa", sequence },
        item: { ...previous.item, body: { ...previous.item.body, state, output } } }],
        finalCursor: { epoch: "qa", sequence } };
    }),
    afterTools: () => setValue(p => ({ ...p,
      rows: [...p.rows, ...Array.from({ length: 200 }, (_, i) => row(p.finalCursor.sequence + i + 1))],
      finalCursor: { epoch: "qa", sequence: p.finalCursor.sequence + 200 } })),
  };
  const session = { page: value, liveText: { subscribe: () => noop, read: () => value.liveText }, activeTurn: activeTurn ?? undefined, loadingOlder, phase: "ready", reconnecting: false,
    draftIdentity: { agentId: "qa", backendProfileId: "local", interactionSessionId: "qa" },
    sending: false, retryTurnAvailable: false, interrupting: false, queuedMessages: [],
    loadOlder: async () => { setLoadingOlder(true); await Promise.resolve();
      setValue(p => ({ ...p, hasMore: p.rows[0].cursor.sequence > 872, rows: [...Array.from({ length: 128 }, (_, i) => row(p.rows[0].cursor.sequence - 128 + i)), ...p.rows] }));
      setLoadingOlder(false); },
    retryConnection: noop, send: async () => {}, retryTurn: async () => {}, editRetryableTurn: noop,
    answerPending: async () => {}, interrupt: async () => {}, dismissActionError: noop,
    dequeueMessage: noop };
  return <div id="pane" style={{height: 600, width: 720, display: new URLSearchParams(location.search).has("hidden") ? "none" : undefined}}><AgentChatSurface session={session} renderPending={pending => <AgentPendingRequestCard pending={pending} busy={false} onAnswer={noop} />} /></div>;
}
// In Work the steps of a turn can arrive after the reply they precede.
function WorkFixture() {
  const [height, setHeight] = useState(0);
  window.showSteps = setHeight;
  const items = Array.from({ length: 40 }, (_, i) => ({
    key: "message:" + i, content: <div style={{ height: 80 }}>Note {i}</div>,
  }));
  if (height) items.splice(-1, 0, { key: "steps", content: <div style={{ height }}>Steps</div> });
  return <div className="flex flex-col" style={{ height: 600, width: 720 }}>
    <AgentChatVirtualTimeline items={items} layout="start" rowsAtEnd />
  </div>;
}
createRoot(document.getElementById("root")).render(new URLSearchParams(location.search).has("work") ? <WorkFixture /> : <Fixture />);
`;

const server = await createServer({
  root,
  configFile: false,
  logLevel: "error",
  server: { host: "127.0.0.1", port: 0 },
  resolve: { alias: { "@": `${root}src` } },
  plugins: [tailwind(), {
    name: "chat-virtualization-fixture",
    enforce: "pre",
    resolveId(id, importer) {
      if (id.endsWith("/__chat_qa.tsx")) return `${root}src/__chat_qa.tsx`;
      if (id.endsWith("/agents/chat/ChatComposer")) return "\0qa-composer";
      if (id === "react-markdown" && importer?.endsWith("/SafeMarkdown.tsx")) return "\0qa-markdown";
    },
    load(id) {
      if (id === `${root}src/__chat_qa.tsx`) return fixture;
      if (id === "\0qa-composer") return "export const ChatComposer = () => null;";
      if (id === "\0qa-markdown") return `
        import Markdown from "react-markdown";
        export * from "react-markdown";
        export default function MeasuredMarkdown(props) {
          window.markdownCalls = (window.markdownCalls ?? 0) + 1;
          return Markdown(props);
        }
      `;
    },
    configureServer(vite) {
      vite.middlewares.use(async (req, res, next) => {
        if (req.url?.split("?")[0] === "/__chat_qa") {
          res.setHeader("Content-Type", "text/html");
          res.end('<link rel="icon" href="data:,"><div id="root"></div><script type="module" src="/__chat_qa.tsx"></script>');
        } else next();
      });
    },
  }],
});

let browser;
try {
  await server.listen();
  browser = await (process.env.AGENT_CHAT_QA_BROWSER === "webkit" ? webkit : chromium).launch({ headless: true, executablePath: process.env.AGENT_CHAT_QA_EXECUTABLE });
  const tab = await browser.newPage({ viewport: { width: 1000, height: 800 } });
  const errors = [];
  tab.on("console", message => { if (message.type() === "error") errors.push(message.text()); });
  tab.on("pageerror", error => { errors.push(error.message); console.error(error.message); });
  await tab.goto(`${server.resolvedUrls.local[0]}__chat_qa?long-list=1`);
  const longScroller = tab.getByRole("log").locator(":scope > div").first();
  await expect(tab.getByText("2000", { exact: true })).toBeVisible();
  const longMetrics = await tab.locator("#pane").evaluate(el => ({
    elements: el.querySelectorAll("*").length,
    listItems: el.querySelectorAll("li").length,
  }));
  console.log(JSON.stringify({ longList: longMetrics }));
  if (process.env.AGENT_CHAT_QA_SCREENSHOT) await tab.screenshot({ path: process.env.AGENT_CHAT_QA_SCREENSHOT.replace(/\.png$/, "-long-list.png") });
  assert.ok(longMetrics.listItems < 100, `Expected a viewport of 2000 list items, got ${longMetrics.listItems}`);
  await longScroller.evaluate(el => { el.scrollTop = 0; });
  await expect(tab.getByText("1", { exact: true })).toBeVisible();
  await expect(tab.getByText("2000", { exact: true })).toHaveCount(0);
  await longScroller.evaluate(el => { el.scrollTop = el.scrollHeight / 2; });
  await expect.poll(() => tab.locator("li").count()).toBeGreaterThan(0);
  assert.ok(await tab.locator("li").count() < 100);
  const listAnchor = () => longScroller.evaluate(el => {
    const top = el.getBoundingClientRect().top;
    const row = [...el.querySelectorAll("li")].find(row => row.getBoundingClientRect().bottom > top);
    return row ? { index: row.getAttribute("aria-posinset"), y: row.getBoundingClientRect().top - top } : null;
  });
  await expect.poll(listAnchor).not.toBeNull();
  const beforeAppend = await listAnchor();
  await tab.evaluate(() => window.chatQa.rewriteList("Message 1000\n\n" + Array.from({ length: 2010 }, (_, i) => (i + 1) + ". List item **" + (i + 1) + "**").join("\n")));
  await expect.poll(listAnchor).toEqual(beforeAppend);
  await tab.locator("#pane").evaluate(el => { el.style.display = "none"; });
  await tab.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  await tab.locator("#pane").evaluate(el => { el.style.display = "block"; });
  await expect.poll(listAnchor).toEqual(beforeAppend);
  await tab.getByRole("button", { name: /latest|최신/ }).click();
  await expect(tab.getByText("2010", { exact: true })).toBeVisible();
  await expect.poll(() => longScroller.evaluate(el => el.scrollHeight - el.scrollTop - el.clientHeight)).toBeLessThan(2);
  await tab.evaluate(() => window.chatQa.rewriteList(Array.from({ length: 2000 }, (_, i) => (i + 1) + ". List item **" + (i + 1) + "** " + "Variable width content. ".repeat(i % 7)).join("\n")));
  await expect(tab.getByText("2000", { exact: true })).toBeVisible();
  await tab.locator("#pane").evaluate(el => { el.style.width = "320px"; });
  await expect.poll(() => longScroller.evaluate(el => el.scrollHeight - el.scrollTop - el.clientHeight)).toBeLessThan(2);
  await longScroller.evaluate(el => { el.scrollTop = el.scrollHeight / 2; });
  await tab.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  const variableAnchor = await listAnchor();
  await expect.poll(listAnchor).toEqual(variableAnchor);
  assert.ok(await tab.locator("li").count() < 100);
  await tab.getByRole("button", { name: /latest|최신/ }).click();
  await expect(tab.getByText("2000", { exact: true })).toBeVisible();

  await tab.goto(`${server.resolvedUrls.local[0]}__chat_qa?work=1`);
  const workScroller = tab.getByRole("log").locator(":scope > div").first();
  const workGap = () => workScroller.evaluate(el => el.scrollHeight - el.scrollTop - el.clientHeight);
  await expect(tab.getByText("Note 39")).toBeInViewport();
  await expect.poll(workGap).toBeLessThan(2);
  await tab.evaluate(() => window.showSteps(160));
  await expect(tab.getByText("Steps")).toBeVisible();
  await expect.poll(workGap).toBeLessThan(2);
  await tab.evaluate(() => window.showSteps(420));
  await expect(tab.getByText("Steps")).toHaveCSS("height", "420px");
  await expect.poll(workGap).toBeLessThan(2);
  await expect(tab.getByText("Note 39")).toBeInViewport();
  console.log("PASS: Work opens at the latest answer even when its steps load later");
  await tab.reload();
  await expect(tab.getByText("Note 39")).toBeInViewport();
  await expect.poll(workGap).toBeLessThan(2);
  await workScroller.evaluate(el => { el.scrollTop -= 16; });
  await expect(tab.getByRole("button", { name: /latest|최신/ })).toBeVisible();
  const workReadingTop = await workScroller.evaluate(el => el.scrollTop);
  await tab.evaluate(() => { document.getElementById("root").hidden = true; window.showSteps(250); });
  await expect(tab.getByText("Steps")).toBeAttached();
  await tab.evaluate(() => { document.getElementById("root").hidden = false; });
  await expect(tab.getByRole("button", { name: /latest|최신/ })).toBeVisible();
  await expect.poll(workGap).toBeGreaterThan(250);
  assert.equal(await workScroller.evaluate(el => el.scrollTop), workReadingTop);
  console.log("PASS: late steps preserve a reader's deliberate upward scroll");

  // Answers that arrive while the pane is hidden or detached (as when moved
  // to another group or background tab) are at the end once shown again (#2492).
  await tab.goto(`${server.resolvedUrls.local[0]}__chat_qa?small=1`);
  await expect(tab.getByText("Message 1119", { exact: true })).toBeVisible();
  const hiddenScroller = tab.getByRole("log").locator(":scope > div").first();
  const hiddenDistanceFromEnd = () =>
    hiddenScroller.evaluate(el => el.scrollHeight - el.scrollTop - el.clientHeight);
  await tab.locator("#pane").evaluate(el => { el.style.display = "none"; });
  await tab.evaluate(() => { window.chatQa.append(); window.chatQa.append(); window.chatQa.append(); });
  await tab.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  await tab.locator("#pane").evaluate(el => { el.style.display = "block"; });
  await expect.poll(hiddenDistanceFromEnd).toBeLessThan(2);
  await expect(tab.getByText("Message 1122", { exact: true })).toBeVisible();
  await expect(tab.getByRole("button", { name: /latest|최신/ })).toHaveCount(0);
  await tab.evaluate(() => {
    const pane = document.getElementById("pane");
    window.__detachedPane = pane;
    pane.remove();
  });
  await tab.evaluate(() => { window.chatQa.append(); window.chatQa.append(); window.chatQa.append(); });
  await tab.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  await tab.evaluate(() => {
    document.getElementById("root").appendChild(window.__detachedPane);
  });
  await expect.poll(hiddenDistanceFromEnd).toBeLessThan(2);
  await expect(tab.getByText("Message 1125", { exact: true })).toBeVisible();
  await expect(tab.getByRole("button", { name: /latest|최신/ })).toHaveCount(0);

  await tab.goto(`${server.resolvedUrls.local[0]}__chat_qa?small=1`);
  await expect(tab.getByText("Message 1119", { exact: true })).toBeVisible();
  const smallScroller = tab.getByRole("log").locator(":scope > div").first();
  const smallDistanceFromEnd = () => smallScroller.evaluate(el => el.scrollHeight - el.scrollTop - el.clientHeight);
  await expect.poll(smallDistanceFromEnd).toBeLessThan(2);
  const smallMetrics = await tab.evaluate(() => ({
    retained: window.chatQa.retained(),
    parsed: window.markdownCalls,
    mounted: document.querySelectorAll("[data-agent-chat-row-anchors]").length,
    elements: document.getElementById("pane").querySelectorAll("*").length,
  }));
  console.log(JSON.stringify({ smallHistory: smallMetrics }));
  assert.ok(smallMetrics.parsed < 40, `Expected bounded Markdown parsing for 120 long answers, got ${smallMetrics.parsed}`);
  assert.ok(smallMetrics.mounted < 32, `Expected bounded small history DOM, got ${smallMetrics.mounted}`);
  await expect(tab.getByText("Message 1000", { exact: true })).toHaveCount(0);
  await smallScroller.evaluate(el => { el.scrollTop = 0; });
  await expect(tab.getByText("Message 1000", { exact: true })).toBeVisible();
  await expect(tab.getByText("Message 1119", { exact: true })).toHaveCount(0);
  await tab.getByRole("button", { name: /latest|최신/ }).click();
  await expect.poll(smallDistanceFromEnd).toBeLessThan(2);
  // Grow across the former cutoff without replacing the geometry owner.
  for (let i = 0; i < 10; i++) {
    await tab.evaluate(() => window.chatQa.append());
    await expect(tab.getByText(`Message ${1120 + i}`, { exact: true })).toBeVisible();
    await expect.poll(smallDistanceFromEnd).toBeLessThan(2);
  }
  await expect(tab.getByText("Message 1129", { exact: true })).toBeVisible();
  assert.ok(await tab.locator("[data-agent-chat-row-anchors]").count() < 32);
  await tab.evaluate(() => window.chatQa.pending());
  await tab.getByRole("radio", { name: "SQLite", exact: true }).check();
  await tab.evaluate(() => document.activeElement.blur());
  await smallScroller.evaluate(el => { el.scrollTop = 0; });
  await expect(tab.getByText("Message 1000", { exact: true })).toBeVisible();
  await tab.locator("#pane").evaluate(el => { el.style.display = "none"; });
  await tab.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  await tab.locator("#pane").evaluate(el => { el.style.display = "block"; });
  await tab.getByRole("button", { name: /latest|최신/ }).click();
  await expect(tab.getByRole("radio", { name: "SQLite", exact: true })).toBeChecked();

  await tab.goto(`${server.resolvedUrls.local[0]}__chat_qa`);
  await tab.getByRole("log").waitFor();
  const settle = () => tab.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  const rows = tab.locator("[data-agent-chat-row-anchors]");
  await rows.first().waitFor();
  const mounted = await rows.count();
  console.log(JSON.stringify({ retained: await tab.evaluate(() => window.chatQa.retained()), mounted }));
  assert.ok(mounted < 128, `Expected bounded mounted history, got ${mounted}`);
  const scroller = tab.getByRole("log").locator(":scope > div").first();
  const distanceFromEnd = () => scroller.evaluate(el => el.scrollHeight - el.scrollTop - el.clientHeight);
  await expect.poll(distanceFromEnd).toBeLessThan(2);
  await expect(tab.getByText("Message 1999", { exact: true })).toBeVisible();
  await tab.evaluate(() => window.chatQa.append());
  await expect.poll(distanceFromEnd).toBeLessThan(2);
  await expect(tab.getByText(/Message 2000/)).toBeVisible();
  for (let i = 0; i < 3; i++) {
    await tab.evaluate(() => window.chatQa.stream());
    await settle();
    await expect.poll(distanceFromEnd).toBeLessThan(2);
  }
  // A trackpad gesture often starts with less than one line. Growing the
  // answer under the reader must not pull the first few pixels back.
  const box = await scroller.boundingBox();
  await tab.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await tab.mouse.wheel(0, -16);
  // WebKit can deliver this wheel tick over several frames.
  await expect.poll(distanceFromEnd).toBe(16);
  const nearEnd = await scroller.evaluate(el => ({ top: el.scrollTop, height: el.scrollHeight }));
  await tab.evaluate(() => window.chatQa.stream());
  await expect.poll(() => scroller.evaluate(el => el.scrollHeight)).toBeGreaterThan(nearEnd.height);
  await tab.waitForTimeout(300);
  const drift = await scroller.evaluate((el, top) => Math.abs(el.scrollTop - top), nearEnd.top);
  assert.ok(drift <= 1, `Streaming pulled the reader by ${drift}px after a small upward scroll`);
  await tab.mouse.wheel(0, 2400);
  await expect.poll(distanceFromEnd).toBeLessThan(2);
  await tab.evaluate(() => window.chatQa.stream());
  await settle();
  await expect.poll(distanceFromEnd).toBeLessThan(2);
  console.log("PASS: a small upward scroll holds the reader's place and returning to the end resumes streaming");
  await tab.locator("#pane").evaluate(el => { el.style.height = "350px"; });
  await expect.poll(distanceFromEnd).toBeLessThan(2);
  await tab.locator("#pane").evaluate(el => { el.style.height = "600px"; el.style.width = "420px"; });
  await expect.poll(distanceFromEnd).toBeLessThan(2);
  await settle();
  await scroller.evaluate(el => { el.scrollTop = el.scrollHeight / 2; });
  await settle();
  const visibleAnchor = (viewport = scroller) => viewport.evaluate(el => {
    const top = el.getBoundingClientRect().top;
    const row = [...el.querySelectorAll("[data-agent-chat-row-anchors]")].find(row => row.getBoundingClientRect().bottom > top && row.getBoundingClientRect().top < top + el.clientHeight);
    return row ? { key: row.dataset.agentChatRowAnchors, y: row.getBoundingClientRect().top - top } : null;
  });
  await expect.poll(visibleAnchor).not.toBeNull();
  const reading = await visibleAnchor();
  await tab.evaluate(() => window.chatQa.stream());
  await settle();
  await expect.poll(visibleAnchor).toEqual(reading);
  await scroller.evaluate(el => { el.scrollTop = 0; });
  await expect(tab.getByText(/Message 1000/)).toBeVisible();
  const beforePrepend = await visibleAnchor();
  await tab.getByRole("button").filter({ hasText: /earlier|이전/ }).click();
  await expect.poll(() => tab.evaluate(() => window.chatQa.retained())).toBe(1129);
  await expect.poll(() => tab.locator(`[data-agent-chat-row-anchors="${beforePrepend.key}"]`).evaluate(el => el.getBoundingClientRect().top)).toBeCloseTo(beforePrepend.y, 0);
  assert.ok(await rows.count() < 128);
  await scroller.evaluate(el => { el.scrollTop = 0; });
  await expect(tab.getByText(/Message 872/)).toBeVisible();
  const beforeFinalPrepend = await visibleAnchor();
  await tab.getByRole("button").filter({ hasText: /earlier|이전/ }).click();
  await expect.poll(() => tab.evaluate(() => window.chatQa.retained())).toBe(1257);
  await expect.poll(() => tab.locator(`[data-agent-chat-row-anchors="${beforeFinalPrepend.key}"]`).evaluate(el => el.getBoundingClientRect().top)).toBeCloseTo(beforeFinalPrepend.y, 0);
  await tab.getByRole("button", { name: /latest|최신/ }).click();
  await expect.poll(distanceFromEnd).toBeLessThan(2);
  await tab.evaluate(() => window.chatQa.reset());
  await expect(tab.getByText("Message 1", { exact: true })).toBeVisible();
  await tab.evaluate(() => window.chatQa.disclosures());
  await settle();
  await scroller.evaluate(el => { el.scrollTop = 0; });
  const disclosure = tab.locator("details").first();
  await disclosure.locator("summary").click();
  await expect(disclosure).toHaveAttribute("open", "");
  await disclosure.locator("summary").focus();
  await scroller.evaluate(el => { el.scrollTop = el.scrollHeight; });
  await settle();
  await expect(disclosure.locator("summary")).toBeFocused();
  await tab.evaluate(() => document.activeElement.blur());
  await settle();
  await expect(tab.getByText("Retained reasoning", { exact: true })).toHaveCount(0);
  await scroller.evaluate(el => { el.scrollTop = 0; });
  await expect(tab.getByText("Retained reasoning", { exact: true })).toBeVisible();
  const tool = tab.locator('[data-agent-chat-row-anchors="qa:1001"]');
  await tool.locator("summary").first().click();
  await tool.locator("details details > summary").click();
  await expect(tab.getByText(/Restored tool output/)).toBeVisible();
  await tab.evaluate(() => document.activeElement.blur());
  await scroller.evaluate(el => { el.scrollTop = el.scrollHeight; });
  await expect(tab.getByText(/Restored tool output/)).toHaveCount(0);
  await scroller.evaluate(el => { el.scrollTop = 0; });
  await expect(tab.getByText(/Restored tool output/)).toBeVisible();
  await tab.evaluate(() => window.chatQa.pending());
  await tab.getByRole("radio", { name: "SQLite", exact: true }).check();
  await tab.evaluate(() => document.activeElement.blur());
  await scroller.evaluate(el => { el.scrollTop = 0; });
  await expect(tab.getByText(/Message 1000/)).toBeVisible();
  await tab.getByRole("button", { name: /latest|최신/ }).click();
  await expect(tab.getByRole("radio", { name: "SQLite", exact: true })).toBeChecked();
  await expect.poll(distanceFromEnd).toBeLessThan(2);
  await settle();
  await expect(tab.getByText("Message 1999", { exact: true })).toBeVisible();

  if (process.env.AGENT_CHAT_QA_SCREENSHOT) await tab.screenshot({ path: process.env.AGENT_CHAT_QA_SCREENSHOT });

  // A turn that fails at once gives its progress line up for the failure under
  // its prompt, so the end changes without a row being added.
  await tab.goto(`${server.resolvedUrls.local[0]}__chat_qa?small=1`);
  await expect(tab.getByText("Message 1119", { exact: true })).toBeVisible();
  await expect.poll(distanceFromEnd).toBeLessThan(2);
  await tab.evaluate(() => window.chatQa.prompt());
  await settle();
  await expect.poll(distanceFromEnd).toBeLessThan(2);
  await tab.evaluate(() => window.chatQa.failTurn());
  await settle();
  await expect.poll(distanceFromEnd).toBeLessThan(2);
  await expect(tab.locator("[data-agent-failed-turn]")).toBeInViewport({ ratio: 1 });

  await tab.goto(`${server.resolvedUrls.local[0]}__chat_qa?hidden=1`);
  await expect.poll(() => tab.evaluate(() => window.chatQa?.retained())).toBe(1000);
  await tab.locator("#pane").evaluate(el => { el.style.display = "block"; });
  await expect(tab.getByText("Message 1999", { exact: true })).toBeVisible();
  await expect.poll(distanceFromEnd).toBeLessThan(2);
  await settle();
  await scroller.evaluate(el => { el.scrollTop = el.scrollHeight / 2; });
  await settle();
  await expect.poll(visibleAnchor).not.toBeNull();
  const beforeHide = await visibleAnchor();
  await tab.locator("#pane").evaluate(el => { el.style.display = "none"; });
  await settle();
  await tab.locator("#pane").evaluate(el => { el.style.display = "block"; });
  await expect.poll(visibleAnchor).toEqual(beforeHide);
  await tab.evaluate(() => window.chatQa.toolBurst());
  const burst = tab.locator('details[class~="group/burst"]');
  await burst.locator(":scope > summary").click();
  await burst.locator("details").first().waitFor({ state: "attached" });
  const burstMetrics = await burst.evaluate(el => ({
    calls: 1000,
    mounted: el.querySelectorAll("details").length,
    elements: el.querySelectorAll("*").length,
  }));
  console.log(JSON.stringify({ toolBurst: burstMetrics }));
  assert.ok(burstMetrics.mounted < 80, `Expected bounded tool rows, got ${burstMetrics.mounted}`);
  const toolViewport = burst.getByRole("region");
  const command = (index) => burst.getByText(`tool-command-${index}`, { exact: true });
  await command(0).click();
  await expect(burst.getByText(/tool-output-0/)).toBeVisible();
  await expect.poll(() => burst.evaluate(el => {
    const first = el.querySelector('[data-index="0"]');
    const next = el.querySelector('[data-index="1"]');
    return next.getBoundingClientRect().top - first.getBoundingClientRect().bottom;
  })).toBeGreaterThanOrEqual(-1);

  await toolViewport.evaluate(el => { el.scrollTop = el.scrollHeight / 2; });
  const visibleTool = () => toolViewport.evaluate(el => {
    const top = el.getBoundingClientRect().top;
    const row = [...el.querySelectorAll("[data-index]")].find(row =>
      row.getBoundingClientRect().bottom > top + 1 && row.getBoundingClientRect().top < top + el.clientHeight);
    return row ? { index: Number(row.dataset.index), y: row.getBoundingClientRect().top - top } : null;
  });
  await expect.poll(visibleTool).not.toBeNull();
  const middle = await visibleTool();
  assert.ok(middle.index > 100 && middle.index < 900);
  await command(middle.index).locator("..").focus();
  await toolViewport.evaluate(el => { el.scrollTop = el.scrollHeight; });
  await expect(command(999)).toBeVisible();
  await expect(command(middle.index).locator("..")).toBeFocused();
  await tab.evaluate(() => document.activeElement.blur());
  await expect(command(middle.index)).toHaveCount(0);
  assert.ok(await burst.locator("details").count() < 80);
  await command(999).click();
  await toolViewport.evaluate(el => { el.scrollTop = el.scrollHeight; });
  await expect(burst.getByText(/tool-output-999/)).toBeVisible();
  await tab.evaluate(() => window.chatQa.updateTool(999, "running", "Live tool result"));
  await expect(burst.getByText(/Live tool result/)).toBeVisible();
  await tab.evaluate(() => window.chatQa.updateTool(999, "failed", "Failed tool result"));
  await expect(burst.getByText(/Failed tool result/)).toBeVisible();
  await command(999).click();
  await expect(burst.getByText(/Failed tool result/)).toHaveCount(0);
  await tab.evaluate(() => window.chatQa.updateTool(999, "failed", "Latest tool failure"));
  await expect(burst.getByText(/Latest tool failure/)).toHaveCount(0);

  await toolViewport.evaluate(el => { el.scrollTop = el.scrollHeight / 2; });
  await settle();
  const beforeCollapse = await visibleTool();
  await burst.locator(":scope > summary").click();
  await expect(toolViewport).toHaveCount(0);
  await burst.locator(":scope > summary").click();
  await expect.poll(visibleTool).toEqual(beforeCollapse);
  await tab.locator("#pane").evaluate(el => { el.style.display = "none"; });
  await settle();
  await tab.locator("#pane").evaluate(el => { el.style.display = "block"; });
  await expect.poll(visibleTool).toEqual(beforeCollapse);
  await tab.evaluate(() => document.activeElement.blur());
  await tab.evaluate(() => window.chatQa.afterTools());
  await scroller.evaluate(el => { el.scrollTop = el.scrollHeight; });
  await expect(toolViewport).toHaveCount(0);
  await scroller.evaluate(el => { el.scrollTop = 0; });
  await expect.poll(visibleTool).toEqual(beforeCollapse);
  await toolViewport.evaluate(el => { el.scrollTop = 0; });
  await expect(burst.getByText(/tool-output-0/)).toBeVisible();
  await command(0).locator("..").focus();
  // Native tab navigation advances into overscan and brings later calls into view.
  for (let i = 0; i < 45; i++) {
    await tab.keyboard.press("Tab");
    await expect(command(i + 1).locator("..")).toBeFocused();
  }
  for (let i = 44; i >= 0; i--) {
    await tab.keyboard.press("Shift+Tab");
    await expect(command(i).locator("..")).toBeFocused();
  }
  await tab.evaluate(() => document.activeElement.blur());
  await toolViewport.evaluate(el => { el.scrollTop = el.scrollHeight; });
  await expect(command(999)).toBeVisible();
  await expect(burst.getByText(/Latest tool failure/)).toHaveCount(0);
  await command(999).click();
  await toolViewport.evaluate(el => { el.scrollTop = el.scrollHeight; });
  await expect(burst.getByText(/Latest tool failure/)).toBeVisible();
  await burst.getByText(/Latest tool failure/).scrollIntoViewIfNeeded();
  await expect(burst.getByText(/Latest tool failure/)).toBeInViewport();
  if (process.env.AGENT_CHAT_QA_SCREENSHOT) await tab.screenshot({ path: process.env.AGENT_CHAT_QA_SCREENSHOT.replace(/\.png$/, "-tools.png") });
  console.log("PASS: tool burst DOM bound, variable heights, keyboard/focus, live failures, disclosure and viewport restoration");
  await tab.evaluate(() => window.chatQa.reset());
  await expect(burst).toHaveCount(0);
  await tab.evaluate(() => window.chatQa.toolBurst(40));
  await burst.locator(":scope > summary").click();
  await expect(burst.locator("details")).toHaveCount(40);
  await command(0).click();
  await expect(burst.getByText(/tool-output-0/)).toBeVisible();
  await tab.evaluate(() => window.chatQa.toolBurst(41));
  await expect(toolViewport).toBeVisible();
  await expect(burst.getByText(/tool-output-0/)).toBeVisible();
  await tab.evaluate(() => window.chatQa.updateTool(40, "failed", "New tool failure"));
  await toolViewport.evaluate(el => { el.scrollTop = el.scrollHeight; });
  await expect(burst.getByText(/New tool failure/)).toBeVisible();
  console.log("PASS: small burst growth retains disclosures and newly mounted failures open");

  // A wheel-driven scroll up through rows that have never been measured. Each
  // row entering above the viewport replaces its estimate with a measurement.
  // WebKit cancels trackpad momentum on a programmatic scroll write, so the
  // gesture itself must not write the scroll position, and no resize callback
  // may leave the visible rows displaced when the frame paints.
  const gestureTab = await browser.newPage({ viewport: { width: 1000, height: 800 } });
  gestureTab.on("pageerror", error => { errors.push(error.message); console.error(error.message); });
  await gestureTab.addInitScript(() => {
    const probe = { gesture: false, writes: [], jumps: [], longTasks: [] };
    window.scrollProbe = probe;
    const scroller = () => document.querySelector('[role="log"] > div');
    probe.anchor = () => {
      const el = scroller();
      if (!el) return null;
      const box = el.getBoundingClientRect();
      const middle = box.top + box.height / 2;
      const row = [...el.querySelectorAll("[data-agent-chat-row-anchors]")]
        .find(row => { const rect = row.getBoundingClientRect(); return rect.top <= middle && rect.bottom > middle; });
      return row ? { key: row.dataset.agentChatRowAnchors, y: row.getBoundingClientRect().top - box.top } : null;
    };
    const NativeResizeObserver = window.ResizeObserver;
    window.ResizeObserver = class extends NativeResizeObserver {
      constructor(callback) {
        super((entries, observer) => {
          const before = probe.gesture ? probe.anchor() : null;
          callback(entries, observer);
          const after = before && probe.anchor();
          if (after && after.key === before.key && Math.abs(after.y - before.y) > 0.5) probe.jumps.push(after.y - before.y);
        });
      }
    };
    const record = kind => probe.writes.push({ kind, gesture: probe.gesture });
    for (const name of ["scrollTo", "scrollBy"]) {
      const native = Element.prototype[name];
      Element.prototype[name] = function (...args) {
        if (this === scroller()) record(name);
        return native.apply(this, args);
      };
    }
    const scrollTop = Object.getOwnPropertyDescriptor(Element.prototype, "scrollTop");
    Object.defineProperty(Element.prototype, "scrollTop", {
      configurable: true,
      get() { return scrollTop.get.call(this); },
      set(value) { if (this === scroller()) record("scrollTop"); scrollTop.set.call(this, value); },
    });
    if (PerformanceObserver.supportedEntryTypes?.includes("longtask")) {
      new PerformanceObserver(list => {
        for (const entry of list.getEntries()) if (probe.gesture) probe.longTasks.push(Math.round(entry.duration));
      }).observe({ type: "longtask" });
    }
  });
  await gestureTab.goto(`${server.resolvedUrls.local[0]}__chat_qa`);
  const gestureScroller = gestureTab.getByRole("log").locator(":scope > div").first();
  const gestureFrame = () => gestureTab.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  await expect(gestureTab.getByText("Message 1999", { exact: true })).toBeVisible();
  await expect.poll(() => gestureScroller.evaluate(el => el.scrollHeight - el.scrollTop - el.clientHeight)).toBeLessThan(2);
  await gestureFrame();
  await gestureTab.waitForTimeout(300);
  const scrollerBox = await gestureScroller.boundingBox();
  await gestureTab.mouse.move(scrollerBox.x + scrollerBox.width / 2, scrollerBox.y + scrollerBox.height / 2);
  await gestureTab.evaluate(() => { window.scrollProbe.gesture = true; });
  const steps = [];
  for (let i = 0; i < 40; i++) {
    const before = await gestureTab.evaluate(() => window.scrollProbe.anchor());
    await gestureTab.mouse.wheel(0, -80);
    await gestureFrame();
    const after = await gestureTab.evaluate(() => window.scrollProbe.anchor());
    steps.push(before && after && before.key === after.key ? Math.round(after.y - before.y) : null);
  }
  const duringGesture = await gestureTab.evaluate(() => ({
    writes: window.scrollProbe.writes.filter(write => write.gesture).length,
    jumps: window.scrollProbe.jumps.slice(),
    longTasks: window.scrollProbe.longTasks.slice(),
    anchor: window.scrollProbe.anchor(),
  }));
  const writesBeforeSettle = await gestureTab.evaluate(() => {
    window.scrollProbe.gesture = false;
    return window.scrollProbe.writes.length;
  });
  await gestureTab.waitForTimeout(400);
  await gestureFrame();
  const afterSettle = await gestureTab.evaluate(() => window.scrollProbe.anchor());
  const settleWrites = await gestureTab.evaluate(() => window.scrollProbe.writes.length) - writesBeforeSettle;
  const gestureMetrics = {
    gestureWrites: duringGesture.writes,
    settleWrites,
    paintedJumps: duringGesture.jumps.length,
    largestJump: Math.max(0, ...duringGesture.jumps.map(Math.abs)),
    longTasks: duringGesture.longTasks.length,
    longestTask: Math.max(0, ...duringGesture.longTasks),
    unevenSteps: steps.filter(step => step !== null && step !== 80).length,
    measuredSteps: steps.filter(step => step !== null).length,
    settleShift: duringGesture.anchor && afterSettle && duringGesture.anchor.key === afterSettle.key
      ? Math.round(afterSettle.y - duringGesture.anchor.y) : null,
  };
  console.log(JSON.stringify({ scrollUpGesture: gestureMetrics }));
  await gestureTab.close();
  assert.equal(gestureMetrics.gestureWrites, 0, "A user scroll gesture must not write the scroll position");
  assert.equal(gestureMetrics.paintedJumps, 0, "Measuring rows above the viewport must not displace visible rows");
  assert.equal(gestureMetrics.unevenSteps, 0, "Visible rows must move exactly with the wheel");
  assert.equal(gestureMetrics.settleShift, 0, "Settling the gesture must not move visible rows");
  console.log("PASS: wheel scroll up through unmeasured history keeps momentum-safe, jump-free geometry");

  // Tall rows first measured during a wheel scroll up shift the content by far
  // more than the wheel moved. Neither that shift nor a row arriving after the
  // gesture may count as reaching the end and bring the view back there.
  const tallTab = await browser.newPage({ viewport: { width: 1000, height: 800 } });
  tallTab.on("pageerror", error => { errors.push(error.message); console.error(error.message); });
  await tallTab.goto(`${server.resolvedUrls.local[0]}__chat_qa?small=1`);
  const tallScroller = tallTab.getByRole("log").locator(":scope > div").first();
  const tallDistance = () => tallScroller.evaluate(el => Math.round(el.scrollHeight - el.scrollTop - el.clientHeight));
  const tallFrame = () => tallTab.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  await expect(tallTab.getByText("Message 1119", { exact: true })).toBeVisible();
  await expect.poll(tallDistance).toBeLessThan(2);
  await tallFrame();
  await tallTab.waitForTimeout(300);
  const tallBox = await tallScroller.boundingBox();
  await tallTab.mouse.move(tallBox.x + tallBox.width / 2, tallBox.y + tallBox.height / 2);
  for (let i = 0; i < 60; i++) {
    await tallTab.mouse.wheel(0, -80);
    await tallFrame();
  }
  // The virtualizer can shift individual rows instead of the whole layer.
  // Measure how much native scrolling takes over while the same row stays put.
  const heldAnchor = await visibleAnchor(tallScroller);
  assert.ok(heldAnchor);
  const heldTop = await tallScroller.evaluate(el => el.scrollTop);
  await tallTab.waitForTimeout(400);
  await tallFrame();
  const shifted = await tallScroller.evaluate(el => el.scrollTop) - heldTop;
  assert.deepEqual(await visibleAnchor(tallScroller), heldAnchor);
  const beforeArrival = await tallDistance();
  await tallTab.evaluate(() => window.chatQa.append());
  await tallFrame();
  await tallTab.waitForTimeout(200);
  const afterArrival = await tallDistance();
  console.log(JSON.stringify({ scrollUpThenArrival: { shifted, beforeArrival, afterArrival } }));
  await tallTab.close();
  assert.ok(shifted > 600, `Expected first measurements to shift the content during the gesture, got ${shifted}`);
  assert.ok(afterArrival >= beforeArrival, "A row arriving after a scroll up must not bring the view to the end");
  console.log("PASS: a scroll up through tall unmeasured rows keeps its place when a row arrives");
  assert.deepEqual(errors, []);
  console.log("PASS: bounded DOM, pagination anchors, live tail, a turn failing at once, resize, disclosure/focus, pending answers and visibility transitions");
} finally {
  await browser?.close();
  await server.close();
}
