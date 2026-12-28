/** Full app + production terminal over the existing synthetic demo transport.
 * Run through test:wide; no native bridge, user data, or live session is used. */
import "../src/styles.css";
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import { decodeTerminalStateRecord } from "@/lib/terminal/protocol/terminalStateProtocol";
import { startApp } from "../src/app";
import { STUDIO_HUB_ID } from "../src/demo/demoData";
import { type HubProbeSession, ipc } from "../src/ipc";
import { type PersonalQuery, personalCommands } from "../src/personalCommands";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "../src/settingsPreferences";
import { watchCommands } from "../src/watchCommands";

if (import.meta.env.VITE_DURE_DEMO !== "1") throw new Error("Wide QA requires the demo transport");
saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "en", haptics: false });

const now = Date.now();
const CHAT_AGENT_ID = "s-chat";
const TALK_AGENT_ID = "s-mobile-folder";
const TALK_PRINCIPAL = "prn-wide-talk";
const TALK_CONVERSATION = "cnv-wide-talk";

const chatAgentSession: HubProbeSession = {
  session_id: CHAT_AGENT_ID,
  session_name: "Wide chat agent",
  workspace_id: "Dure",
  session_class: "chat_owned",
  lifecycle: "running",
  provider_id: "claude-code",
  launch_program: null,
  runner_principal: "seung",
  runner_instance: "i-1",
  channel_epoch: "e-1",
  host_instance_id: "box-studio",
  terminal_epoch: "epoch-s-chat",
  capabilities: [],
  ready: true,
  agent_chat: true,
  box_id: "this-laptop",
  box_label: "mac-studio",
  presentation: {
    projectId: "dure",
    projectName: "Dure",
    kind: "agent",
    provider: "claude-code",
    cwd: "/Users/seung/Dev/Dure",
    detail: "Waiting for next prompt",
    detailSource: "activity",
    activityAt: now - 3 * 60_000,
    displayState: "waiting",
    agentId: CHAT_AGENT_ID,
  },
};

const talkMessages = [
  {
    id: "m-1",
    conversation: TALK_CONVERSATION,
    seq: 1,
    author: "me",
    body: "Can you check the two-column header layout?",
    createdAtMs: now - 5 * 60_000,
  },
  {
    id: "m-2",
    conversation: TALK_CONVERSATION,
    seq: 2,
    author: TALK_PRINCIPAL,
    body: "Checked both landscape and tablet widths. Ready for review.",
    createdAtMs: now - 60_000,
  },
];

const talkRecent: TeamRecentConversation = {
  conversation: TALK_CONVERSATION,
  kind: "dm",
  with: [{ principal: TALK_PRINCIPAL, kind: "agent", agentId: TALK_AGENT_ID, name: "Folder view" }],
  newest: { seq: 2, atMs: now - 60_000, author: TALK_PRINCIPAL, text: talkMessages[1].body, files: 0 },
  unread: 0,
  asking: 0,
  lastReadSeq: 2,
};

const evidence = {
  attachments: [] as string[],
  detaches: [] as (string | undefined)[],
  inputs: [] as { attachment: string; kind: string; text?: string; key?: string }[],
  resizes: [] as { attachment: string; columns: number; rows: number }[],
  frames: [] as { attachment: string; followTail: boolean }[],
  catalogRevision: 0,
};
const original = { ...ipc };
ipc.attachHubSession = async (...args) => {
  const attached = await original.attachHubSession(...args);
  evidence.attachments.push(attached.terminal.attachment_id);
  return attached;
};
ipc.detachSession = async id => {
  evidence.detaches.push(id);
  return original.detachSession(id);
};
ipc.sendTerminalRecord = (attachment, bytes) => {
  const body = decodeTerminalStateRecord(bytes).record.body;
  if (body.case === "inputIntent") {
    const intent = body.value.intent;
    if (intent.case === "resize") evidence.resizes.push({ attachment, columns: intent.value.columns, rows: intent.value.rows });
    else evidence.inputs.push({ attachment, kind: intent.case ?? "unknown",
      ...(intent.case === "text" || intent.case === "paste" ? { text: new TextDecoder().decode(intent.value.utf8) } : {}),
      ...(intent.case === "key" ? { key: intent.value.key } : {}),
    });
  }
  return original.sendTerminalRecord(attachment, bytes);
};
ipc.nextTerminalRecord = async attachment => {
  const bytes = await original.nextTerminalRecord(attachment);
  // Runtime observations are JSON control records, not terminal frames.
  if (new Uint8Array(bytes)[0] !== 123) {
    const body = decodeTerminalStateRecord(new Uint8Array(bytes)).record.body;
    if (body.case === "viewportFrame") evidence.frames.push({ attachment, followTail: body.value.followTail });
  }
  return bytes;
};
ipc.hubAgentChatTimeline = async (id, target, before, limit, personViews) => {
  if (id === STUDIO_HUB_ID && target.agentId === CHAT_AGENT_ID) {
    return {
      outcome: "timeline",
      timeline: {
        provider_id: "claude",
        items: [
          { kind: "message", sequence: 1, role: "user", text: "Check the wide-window header." },
          { kind: "message", sequence: 2, role: "agent", text: "The Work list sits beside the conversation." },
        ],
        history_complete: true,
        latest: 2,
        pending: [],
        queued: [],
      },
    };
  }
  return original.hubAgentChatTimeline(id, target, before, limit, personViews);
};
ipc.hubOpen = async id => {
  const result = await original.hubOpen(id);
  const sessions = id === STUDIO_HUB_ID ? [...result.sessions, chatAgentSession] : result.sessions;
  const withPersonal = id === STUDIO_HUB_ID ? { ...result, personal: true, sessions } : { ...result, sessions };
  if (!evidence.catalogRevision) return withPersonal;
  return { ...withPersonal, sessions: withPersonal.sessions.map(session => ({ ...session,
    session_name: `${session.session_name} · refreshed ${evidence.catalogRevision}`,
  })) };
};
personalCommands.hubPersonalQuery = async (_place: string, query: PersonalQuery) => {
  if (query.read === "timeline") {
    return { result: { answer: { answer: "messages", with: { messages: talkMessages, more: false } } } };
  }
  return { result: { answer: { answer: "recent", with: { organizationId: "org-1", items: [talkRecent] } } } };
};
personalCommands.hubPersonalCommand = async () => ({ result: { reply: { reply: "done" } } });
watchCommands.hubPersonalWatch = async (_place, onNotice) => {
  queueMicrotask(() => onNotice("changed"));
  return () => {};
};
Object.assign(window, { wideQA: evidence });
const dispose = startApp(document.querySelector<HTMLElement>("#root")!);
window.addEventListener("pagehide", dispose, { once: true });
import.meta.hot?.dispose(dispose);
