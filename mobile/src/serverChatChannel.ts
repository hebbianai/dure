/**
 * How the chat of a session on a server this phone reaches over SSH reads
 * and writes (#384): each read, image and prompt asked of the server itself,
 * and the transcript followed on one stream while the agent works (#2006).
 * During a turn it sends where the provider's prompt takes typed input and
 * the server's Host negotiates that (#2007, [`serverChatOffers`]).
 * `sessionNow` names the exact fence the server is asked by, read from the
 * screen each time: a reconnect after the agent's Host moved brings a new
 * one.
 */

import { CHAT_TRANSCRIPT_LIMIT, serverChatOffers } from "./chat";
import { askByRecord } from "./chatImages";
import type { ChatViewOptions } from "./chatView";
import { ipc } from "./ipc";
import type { RemoteSession } from "./sessions";

export function serverChatChannel(
  serverId: string,
  sessionNow: () => RemoteSession,
): Pick<ChatViewOptions, "fetch" | "follow" | "readImage" | "send" | "promptWhileWorking"> {
  return {
    fetch: (after) => ipc.sshConversationTranscript(serverId, sessionNow(), after, CHAT_TRANSCRIPT_LIMIT),
    follow: (after, onNotice) =>
      ipc.sshConversationFollow(serverId, sessionNow(), after, CHAT_TRANSCRIPT_LIMIT, onNotice),
    readImage: askByRecord((conversationId, record, attached) =>
      ipc.sshConversationImages(serverId, sessionNow(), conversationId, record, attached),
    ),
    send: (text, prompt) => {
      const session = sessionNow();
      return ipc.sshAgentPrompt(serverId, session, text, prompt.terminalEpoch, prompt.conversationId, {
        acceptsInputWhileWorking: serverChatOffers(session).promptWhileWorking,
      });
    },
    ...serverChatOffers(sessionNow()),
  };
}
