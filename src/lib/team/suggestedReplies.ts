import { create } from "zustand";
import { type ConversationKey, dmPartner, suggestedReplyMessage, type TeamChannelsSnapshot, type TeamConversation, type TeamNotice } from "@/lib/team/teamModel";

export interface PressedReply {
	/** The message it answers. */
	readonly seq: number;
	readonly state: "sending" | "sent" | "refused";
	readonly notice?: TeamNotice;
}

/** The reply last pressed in each conversation. Kept apart from its row,
 * which goes whenever another conversation shows: the same press must not go
 * out twice while the host is slow. */
export const usePressedReplies = create<{ pressed: ReadonlyMap<ConversationKey, PressedReply> }>(() => ({
	pressed: new Map(),
}));

export const holdReply = (key: ConversationKey, reply: PressedReply) =>
	usePressedReplies.setState(({ pressed }) => ({ pressed: new Map(pressed).set(key, reply) }));

/** Only the last message may offer replies. A page can end before the
 * conversation does, or already hold a newer post than the list shows. */
export function suggestedReplySeq(
	snapshot: Pick<TeamChannelsSnapshot, "viewer" | "directory" | "messages" | "unsent">,
	key: ConversationKey,
	conversation: TeamConversation,
	inThread: boolean,
): number | undefined {
	if (inThread || !conversation.parties?.includes(snapshot.viewer)) return undefined;
	const partner = dmPartner(snapshot, conversation);
	if (partner?.kind !== "agent") return undefined;
	if (snapshot.unsent?.get(key)?.some((change) => change.change === "post")) return undefined;
	return suggestedReplyMessage(snapshot.messages.get(key), partner.id, conversation.lastSeq)?.seq;
}
