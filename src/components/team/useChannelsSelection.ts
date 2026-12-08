import { useEffect, useState } from "react";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import type { TeamListedConversation } from "@/lib/team/teamModel";

/** What the Channels view shows now, shared by its sidebar column and its
 * main area: the organization (the person's own first), its conversations,
 * and the one selected (the last one shown there, else its first channel). */
export function useChannelsSelection() {
	const { snapshot } = useTeamChannels();
	const view = useChannelsView();
	const organization =
		snapshot.organizations.find((each) => each.id === view.organization) ??
		snapshot.organizations[0];
	const listed = organization ? (snapshot.conversations[organization.id] ?? []) : [];
	const remembered = organization && view.conversations[organization.id];
	const selected =
		listed.find((each) => each.conversation.id === remembered) ??
		listed.find((each) => each.conversation.kind === "channel") ??
		listed[0];
	return {
		organization,
		listed,
		selected,
		panel: view.panel,
		selectOrganization: view.selectOrganization,
		select: (conversation: string) =>
			organization && view.selectConversation(organization.id, conversation),
		openPanel: view.openPanel,
	};
}

/** Where the "new" line stays while a conversation is open: the read mark it
 * had when it was opened. Showing it reads it, up to its newest message. */
export function useReadingMark(listed: TeamListedConversation): number {
	const { actions } = useTeamChannels();
	const { id, lastSeq } = listed.conversation;
	const [mark] = useState(listed.lastReadSeq);
	useEffect(() => {
		if (lastSeq > listed.lastReadSeq) void actions.markRead(id, lastSeq);
	}, [actions, id, lastSeq, listed.lastReadSeq]);
	return mark;
}
