/**
 * The session screens that are a chat and nothing else, and the one chat
 * such a screen keeps: a chat-owned agent's (#562), which has no terminal,
 * and an ended agent's last conversation, read only (#844), whose terminal
 * is gone. Both open from a computer's row without attaching anything, and
 * stand on one screen: a header over the chat (`renderAgentChatScreen`).
 */

import { AGENT_CHAT_PAGE } from "./agentChat";
import { createAgentChatView, renderAgentChatScreen } from "./agentChatView";
import { CHAT_TRANSCRIPT_LIMIT } from "./chat";
import type { CopyText } from "./chatCodeBlock";
import { createEndedChatView } from "./endedChatView";
import { type HubProbeSession, ipc } from "./ipc";
import { type RemoteSession, sessionTitle } from "./sessions";

/** A chat-only screen: the computer's row it opened from. */
interface ChatOnlyScreen {
  readonly source: { readonly id: string; readonly label: string; readonly boxId: string };
  readonly session: RemoteSession;
}

/** Whether a computer's row opens on a chat alone: a chat-owned agent's, or
 * an ended agent's whose computer reads its last conversation. */
export function opensChatOnly(session: RemoteSession): boolean {
  const offers = session as Partial<HubProbeSession>;
  return offers.agent_chat === true || (offers.last_conversation === true && !session.ready);
}

interface ChatOnlyController {
  mount(container: HTMLElement): void;
  setVisible(visible: boolean): void;
  dispose(): void;
}

/** The chat a chat-only screen shows, made for its row. */
function chatOf({ source, session }: ChatOnlyScreen, deps: ChatOnlyDeps): ChatOnlyController {
  const offers = session as Partial<HubProbeSession>;
  if (offers.agent_chat === true) {
    const target = { boxId: source.boxId, agentId: session.session_id };
    return createAgentChatView({
      fetch: (before) => ipc.hubAgentChatTimeline(source.id, target, before, AGENT_CHAT_PAGE),
      act: (action) => ipc.hubAgentChatAction(source.id, target, action),
      copyText: deps.copyText,
      watch: offers.chat_watch === true ? (onNotice) => ipc.hubAgentChatWatch(source.id, target, onNotice) : undefined,
    });
  }
  const target = { boxId: source.boxId, workspaceId: session.workspace_id, sessionId: session.session_id };
  return createEndedChatView({
    fetch: () => ipc.hubConversationTranscript(source.id, target, undefined, CHAT_TRANSCRIPT_LIMIT),
    readImage: (conversationId, image) => ipc.hubConversationImage(source.id, target, conversationId, image),
    copyText: deps.copyText,
    holdBack: deps.holdBack,
    ...(offers.presentation?.activityAt === undefined ? {} : { activityAt: offers.presentation.activityAt }),
  });
}

interface ChatOnlyDeps {
  readonly copyText: CopyText;
  readonly holdBack: (close: () => void) => () => void;
}

/**
 * The chat of the chat-only screen that is up: made when its screen is
 * drawn, kept across renders while that row's screen stays up, and let go
 * once another screen is up.
 */
export function createChatOnlyScreens(deps: ChatOnlyDeps) {
  let kept: { readonly key: string; readonly chat: ChatOnlyController } | undefined;
  const keyOf = ({ source, session }: ChatOnlyScreen) =>
    JSON.stringify([source.id, source.boxId, session.session_id]);
  const letGo = () => {
    kept?.chat.dispose();
    kept = undefined;
  };
  return {
    render(screen: ChatOnlyScreen, back: () => void): HTMLElement {
      const key = keyOf(screen);
      if (kept?.key !== key) {
        letGo();
        kept = { key, chat: chatOf(screen, deps) };
      }
      const { chat } = kept;
      return renderAgentChatScreen(
        { title: sessionTitle(screen.session), machine: screen.source.label },
        { back, chat: (container) => chat.mount(container) },
      );
    },
    /** After a render: the chat-only screen now up, or none. Its chat is
     * shown; any other is let go. */
    sync(screen: ChatOnlyScreen | undefined): void {
      if (!screen || kept?.key !== keyOf(screen)) letGo();
      kept?.chat.setVisible(true);
    },
    dispose: letGo,
  };
}
