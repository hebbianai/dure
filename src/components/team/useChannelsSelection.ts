import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { useOptionalTeamFlows } from "@/components/team/flows/TeamFlowsContext";
import { choiceToShow, useChannelsView } from "@/lib/team/channelsViewStore";
import { isQuestionWorkspace } from "@/lib/team/flows/workspaceFlows";
import { organizationControls } from "@/lib/team/grantedControls";
import type { ConversationKey, TeamPlaceNotice } from "@/lib/team/teamModel";

/** Work creates the sole private channel and its invitation together.
 * Never offer the general channel and role pickers for that workspace,
 * even while the window still holds grants from before creation. */
export function useChannelMenuControls(organization?: { id: string; granted: readonly string[] }) {
	const flows = useOptionalTeamFlows();
	const questions = organization && flows && isQuestionWorkspace(flows.snapshot, organization.id);
	return organizationControls(questions ? [] : (organization?.granted ?? []));
}

/** What the Channels view shows now, shared by its sidebar column and its
 * main area: the team workspace, its conversations,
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

/** The conversation-specific actions that become available after the first send. */
export function useComposerConversation(conversation: ConversationKey, threadRoot?: number) {
	const { snapshot, actions } = useTeamChannels();
	const { organization, listed } = useChannelsSelection();
	const row = listed.find((each) => each.key === conversation);
	return {
		snapshot, actions, organization, conversation, threadRoot,
		place: row?.placeNotice,
		replies: threadRoot === undefined && organization?.answers === true && row?.conversation.kind === "dm",
	};
}
