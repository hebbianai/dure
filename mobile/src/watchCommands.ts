/**
 * The commands that hold a watch on what a chat shows (#592, #827, #2006):
 * a computer's, which says only that the conversation changed, and a
 * server's followed transcript, which hands over each answer itself because
 * every read over SSH is a new exec channel. Each resolves once the watch was
 * taken, with the function that stops it (`hub_unwatch` stops every watch),
 * and fails when it could not be opened. `ended` is always the last notice.
 */

import type { AgentLoadNotice } from "./agentLoadWire";
import { Channel } from "@tauri-apps/api/core";
import { invoke } from "./invokeCommand";
import { placeOf } from "./personalPlaces";
import type {
  AgentChatTarget,
  ConversationCursor,
  ConversationSession,
  ConversationTranscriptAnswer,
  WatchNotice,
} from "./ipc";
import type { RemoteSession } from "./sessions";

/**
 * What a server's followed transcript tells its chat
 * (`ssh_conversation_follow`): an answer, read on from the one before, or the
 * end.
 */
export type FollowNotice = { readonly answer: ConversationTranscriptAnswer } | "ended";

async function openWatch<N>(
  command:
    | "hub_agent_chat_watch"
    | "hub_conversation_watch"
    | "hub_personal_watch"
    | "ssh_conversation_follow",
  args: Record<string, unknown>,
  onNotice: (notice: N) => void,
): Promise<() => void> {
  const channel = new Channel<N>();
  channel.onmessage = onNotice;
  const watchId = await invoke<number>(command, { ...args, channel });
  return () => {
    void invoke<boolean>("hub_unwatch", { watchId }).catch(() => {});
  };
}

function chatNotices(onNotice: (notice: WatchNotice) => void, onLoad?: (notice: AgentLoadNotice) => void) {
  return (notice: WatchNotice | AgentLoadNotice) => {
    if (typeof notice === "string") onNotice(notice);
    else onLoad?.(notice);
  };
}

export const watchCommands = {
  /**
   * Be told when a chat-owned agent's conversation changes
   * (`AgentChatWatchV1`), while its chat is shown. Asked only where the row
   * carries `chat_watch`.
   */
  hubAgentChatWatch: (hubId: string, target: AgentChatTarget, onNotice: (notice: WatchNotice) => void, onLoad?: (notice: AgentLoadNotice) => void) =>
    openWatch("hub_agent_chat_watch", { id: hubId, input: target }, chatNotices(onNotice, onLoad)),

  /**
   * Be told when a terminal agent's transcript grows (`ConversationWatchV1`),
   * while its chat is shown, even at rest. Each notice reads what was
   * appended. Asked only where the row carries `chat_watch`.
   */
  hubConversationWatch: (hubId: string, session: ConversationSession, onNotice: (notice: WatchNotice) => void, onLoad?: (notice: AgentLoadNotice) => void) =>
    openWatch("hub_conversation_watch", { id: hubId, input: session }, chatNotices(onNotice, onLoad)),

  /**
   * Be told when an agent says something to the person, or they read it on
   * another screen (`PersonalWatchV1`), at a place (`personalPlaces.ts`).
   * Asked only where the computer's listing says `personal`.
   */
  hubPersonalWatch: (place: string, onNotice: (notice: WatchNotice) => void) => {
    const { hubId, boxId } = placeOf(place);
    return openWatch("hub_personal_watch", { id: hubId, boxId }, onNotice);
  },

  /**
   * Follow a server session's transcript while its chat is shown and the
   * agent works, over this phone's SSH connection: one stream whose notices
   * are the answers `sshConversationTranscript` would get, each read on from
   * the one before (the first from `after`). Asked only of a server whose
   * answer named where its read ended, which only a server that serves the
   * stream does; one whose Dure CLI predates it fails with
   * `conversation_server_update_required`.
   */
  sshConversationFollow: (
    serverId: string,
    session: RemoteSession,
    after: ConversationCursor | undefined,
    limit: number | undefined,
    onNotice: (notice: FollowNotice) => void,
  ) =>
    openWatch<FollowNotice>(
      "ssh_conversation_follow",
      { serverId, session, after: after ?? null, limit: limit ?? null },
      onNotice,
    ),
};
