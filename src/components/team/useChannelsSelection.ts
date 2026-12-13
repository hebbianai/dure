import { useEffect, useState } from "react";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { choiceToShow, useChannelsView } from "@/lib/team/channelsViewStore";
import type { ConversationKey, TeamListedConversation, TeamPlaceNotice } from "@/lib/team/teamModel";
import { settle } from "@/lib/team/teamNotices";

/** What the Channels view shows now, shared by its sidebar column and its
 * main area: the organization (the person's own first), its conversations,
 * and the one selected (the last one shown there, else its first channel). */
export function useChannelsSelection() {
	const { snapshot } = useTeamChannels();
	const view = useChannelsView();
	const find = (id: string | null) => snapshot.organizations.find((each) => each.id === id);
	// One chosen and still to be listed moves no one from what is on screen.
	const choice = choiceToShow(
		view,
		(id, conversation) =>
			find(id) !== undefined &&
			(conversation === undefined ||
				snapshot.conversations.get(id)?.some((each) => each.key === conversation) === true),
	);
	const organization = find(choice?.organization ?? view.shown) ?? snapshot.organizations[0];
	const listed = organization ? (snapshot.conversations.get(organization.id) ?? []) : [];
	const remembered = choice?.conversation ?? (organization && view.conversations.get(organization.id));
	const selected =
		listed.find((each) => each.key === remembered) ??
		listed.find((each) => each.conversation.kind === "channel") ??
		listed[0];
	return {
		organization,
		listed,
		selected,
		// Only where it was opened.
		panel: view.panel && view.panel.conversation === selected?.key ? view.panel : null,
		selectOrganization: view.selectOrganization,
		select: view.selectConversation,
		openPanel: view.openPanel,
		creatingChannel: organization !== undefined && view.creatingChannel?.organization === organization.id,
		setCreatingChannel: (creating: boolean) =>
			view.setCreatingChannel(creating && organization ? organization.id : null),
	};
}

/** What `conversation` says where its host tells of it as another place. */
export function usePlaceNotice(conversation: ConversationKey): TeamPlaceNotice | undefined {
	const { listed } = useChannelsSelection();
	return listed.find((each) => each.key === conversation)?.placeNotice;
}

/** Where the "new" line stays while a conversation is open: the read mark it
 * had when it was opened. Showing it reads it, up to its newest message. */
export function useReadingMark(listed: TeamListedConversation): number {
	const { actions } = useTeamChannels();
	const { key } = listed;
	const { lastSeq } = listed.conversation;
	const [mark] = useState(listed.lastReadSeq);
	useEffect(() => {
		// Reading is best effort: a refused mark only leaves the count.
		if (lastSeq > listed.lastReadSeq) void settle(() => actions.markRead(key, lastSeq));
	}, [actions, key, lastSeq, listed.lastReadSeq]);
	return mark;
}
