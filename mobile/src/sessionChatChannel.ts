import type { SessionSource } from "./allSessions";
import type { ApprovalGate } from "./approvalGate";
import { CHAT_TRANSCRIPT_LIMIT, hubChatOffers } from "./chat";
import { hubChatAnswers } from "./chatAnswers";
import { queueKey, serverQueueKey } from "./chatQueue";
import type { ChatViewOptions } from "./chatView";
import { type HubProbeSession, ipc } from "./ipc";
import { serverChatChannel } from "./serverChatChannel";
import type { RemoteSession } from "./sessions";

interface SessionChat {
  source: SessionSource;
  session: RemoteSession & Partial<HubProbeSession>;
}

export function chatKeyOf(screen: SessionChat | undefined): string | undefined {
  if (!screen) return undefined;
  const { source, session } = screen;
  return source.kind === "hub"
    ? queueKey(source.id, source.boxId, session.workspace_id, session.session_id)
    : serverQueueKey(source.id, session.workspace_id, session.session_id);
}

/** The terminal tab's chat reads and writes through its computer, or the server itself. */
export function sessionChatChannel(
  { source, session }: SessionChat,
  deps: {
    current: () => RemoteSession | undefined;
    viewed: () => boolean;
    attached: () => ApprovalGate | undefined;
    home: () => ApprovalGate;
    fresh: (hubId: string) => Promise<readonly HubProbeSession[] | undefined>;
    searchChanged: () => void;
    move: (next: HubProbeSession, current: () => boolean) => Promise<boolean>;
  },
): Pick<ChatViewOptions,
  "replyKey" | "fetch" | "send" | "promptWhileWorking" | "pictures" | "backgroundWork" | "answerApproval" |
  "answerQuestion" | "readImage" | "watch" | "follow" | "load"> {
  if (source.kind === "ssh") return serverChatChannel(source.id, () => deps.current() ?? session);
  const target = { boxId: source.boxId, workspaceId: session.workspace_id, sessionId: session.session_id };
  const agentId = session.presentation?.agentId;
  return {
    replyKey: { hubId: source.place, agentId: session.session_id },
    fetch: after => ipc.hubConversationTranscript(source.id, target, after, CHAT_TRANSCRIPT_LIMIT, deps.viewed()),
    readImage: (conversationId, image) => ipc.hubConversationImage(source.id, target, conversationId, image),
    watch: session.chat_watch === true
      ? (notice, load) => ipc.hubConversationWatch(source.id, target, notice, load) : undefined,
    load: agentId && session.chat_watch === true ? {
      hubId: source.id, target: { boxId: source.boxId, agentId },
      fresh: () => deps.fresh(source.id), terminal: { session, move: deps.move, searchChanged: deps.searchChanged },
    } : undefined,
    ...(session.background_work === true
      ? { backgroundWork: () => ipc.hubAgentBackgroundWork(source.id, target) }
      : {}),
    ...hubChatAnswers(session, source.id, target, deps.attached, deps.home),
    send: (text, prompt, pictures, keep) =>
      ipc.hubAgentPrompt(source.id, target, text, prompt.terminalEpoch, prompt.conversationId, pictures, keep),
    ...hubChatOffers(session),
  };
}
