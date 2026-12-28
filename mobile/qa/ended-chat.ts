/**
 * An ended agent's last conversation, read only, with fixture answers, for
 * design captures (`ended-chat.html`, #844): `&lang=en|ko` as the other
 * pages, and `?case=` what the computer answers:
 * - `few` (default): a short conversation, ended 22 hours ago;
 * - resume, resuming, failed, refused, account_unavailable, folder_gone: one press of Resume on an unexpected exit;
 * - `resting`: the same one, of an agent that rests (#3928);
 * - `long`: a resting agent with a long name (#4179);
 * - `many`: a long one, which leaves its earliest messages out;
 * - `none`: the computer recorded no conversation for the agent;
 * - `unread`: the computer could not answer, which offers Try again.
 */
import "../src/styles.css";
import { renderAgentChatScreen } from "../src/agentChatScreen";
import { createEndedChatView } from "../src/endedChatView";
import type { ConversationEntry } from "../src/conversationEntryWire";
import type { ConversationTranscriptAnswer } from "../src/ipc";
import { watchTextSize } from "../src/textSize";
import { applyQaLanguage } from "./language";

const query = new URLSearchParams(location.search);
applyQaLanguage(query);
watchTextSize();

const HOUR = 60 * 60 * 1_000;
const shown = query.get("case") ?? "few";

const FEW: ConversationEntry[] = [
  { role: "user", text: "The menu bar flickers when the window loses focus. Find out why and fix it." },
  {
    role: "agent",
    text:
      "The flicker comes from `MenuBar` re-measuring on every `blur`.\n\nI moved the measurement into a `ResizeObserver`, so it runs only when the bar's size changes:\n\n```ts\nconst observer = new ResizeObserver(() => measure());\nobserver.observe(bar);\n```\n\nThe menu tests pass.",
  },
  { role: "user", text: "Commit it and open a pull request." },
  { role: "agent", text: "Committed as `fix(menu): measure the bar only when it resizes` and opened the pull request." },
];

function many(): ConversationEntry[] {
  const entries: ConversationEntry[] = [];
  for (let turn = 1; turn <= 30; turn++) {
    entries.push(
      { role: "user", text: `Step ${turn}: run the login suite against build ${100 + turn}.` },
      { role: "agent", text: `Build ${100 + turn}: 48 of 48 login tests pass. Nothing flaked.` },
    );
  }
  return entries;
}

function answer(): ConversationTranscriptAnswer {
  if (shown === "none") {
    return { outcome: "refused", entries: [], history_complete: false, code: "conversation_unknown", detail: "none" };
  }
  const entries = shown === "many" ? many() : FEW;
  return {
    outcome: "transcript",
    provider: "claude",
    conversation_id: "conversation-qa",
    entries,
    history_complete: shown !== "many",
    final_response: entries[entries.length - 1]?.text ?? null,
  };
}

const title = shown === "long" ? "MenuBarMeasurementAndWindowFocusRegressionInvestigation" : "menu-flicker";
const resumeScene = ["resume", "resuming", "failed", "refused", "account_unavailable", "folder_gone"].includes(shown);
const chat = createEndedChatView({
  fetch: async () => {
    if (shown === "unread") throw new Error("the computer closed without answering");
    return answer();
  },
  copyText: async () => true,
  resume: resumeScene ? async () => {
    if (shown === "refused" || shown === "failed" || shown === "account_unavailable" || shown === "folder_gone") return shown;
    if (shown === "resuming") await new Promise<void>(() => {});
  } : undefined,
  activityAt: Date.now() - 22 * HOUR,
  ...(shown === "resting" || shown === "long" ? {
    restingSinceMs: Date.now() - 50 * HOUR,
    write: () => ({ name: title, open: async () => undefined }),
  } : {}),
});
document.querySelector("#root")?.replaceChildren(
  renderAgentChatScreen(
    { title, machine: "MacBook Pro" },
    { back: () => {}, chat: (container) => chat.mount(container) },
  ),
);
chat.setVisible(true);
if (resumeScene && shown !== "resume") document.querySelector<HTMLButtonElement>(".chat__closed button")?.click();
