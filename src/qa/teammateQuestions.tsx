// An owner's two conversations, with a separate team host and device client.
// The real Work view supplies the personal conversation underneath this.
import { type ReactNode, useMemo, useSyncExternalStore } from "react";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { JoinedChannels } from "@/components/team/TeamClientSource";
import { TeamFlowsProvider } from "@/components/team/flows/TeamFlowsContext";
import { TeamFlowsDialogs } from "@/components/team/flows/TeamFlowsEntry";
import { rememberAgentChannel } from "@/lib/team/agentChannels";
import { channelsActions, channelsSnapshot } from "@/lib/team/client/channelsSource";
import { createFakeTeamHost } from "@/lib/team/client/fakeTeamClient";
import { createTeamClientStore } from "@/lib/team/client/teamClientStore";
import { flowsWorkspaces } from "@/lib/team/flows/workspaceHalf";
import { createFakeTeamFlows } from "@/qa/teamFlowsFixture";

export async function teammateFixture(agentId: string, agentName: string, body: string) {
	const organization = "org-questions";
	const conversation = "questions";
	const channel = { agentId, agentName, organization, conversation };
	const host = createFakeTeamHost([{
		workspace: { id: organization, principal: "owner", founded: true, manages: true, name: "Questions" },
		people: [
			{ kind: "person", id: "owner", name: "Owner", handle: "owner", role: "owner" },
			{ kind: "person", id: "guest", name: "Teammate", handle: "guest", role: "member" },
		],
		granted: ["organization.read", "member.revoke"],
		conversations: [{
			conversation: { id: conversation, name: agentName, kind: "channel", visibility: "private", lastSeq: 1 },
			members: ["owner", "guest"], lastReadSeq: 0,
			granted: ["conversation.read", "message.post", "thread.reply"],
			messages: [{
				id: "q1", conversation, author: "guest", createdAtMs: Date.now(), seq: 1,
				clientId: "first-question", mentions: [], body, replies: 0,
			}],
		}],
	}]);
	const store = createTeamClientStore(host.client);
	await store.start();
	await rememberAgentChannel(channel);
	const actions = channelsActions(store, host.client);
	const fake = createFakeTeamFlows("start", { onWorkspace() {}, onGone() {} });
	return { host, store, channel, stop: store.stop, actions, fake };
}

export function TeammateFixture({ fixture, children }: {
	fixture?: Awaited<ReturnType<typeof teammateFixture>>;
	children: ReactNode;
}) {
	return fixture ? <Joined fixture={fixture}>{children}</Joined> : children;
}

function Joined({ fixture, children }: {
	fixture: Awaited<ReturnType<typeof teammateFixture>>;
	children: ReactNode;
}) {
	const { host, store, channel: { organization }, actions, fake } = fixture;
	const state = useSyncExternalStore(store.subscribe, store.getState);
	const source = useMemo(() => ({
		client: host.client, snapshot: channelsSnapshot(state, organization, false, "team"), actions,
	}), [host, state, organization, actions]);
	const snapshot = {
		...fake.getSnapshot(),
		workspaces: flowsWorkspaces(state.workspaces),
		hosted: [{ id: organization, name: "Questions", created: true, state: "active" as const }],
	};
	return (
		<TeamChannelsProvider source={source}>
			<TeamFlowsProvider source={{ snapshot, actions: fake.actions }}>
				<JoinedChannels.Provider value={source}>{children}</JoinedChannels.Provider>
				<TeamFlowsDialogs />
			</TeamFlowsProvider>
		</TeamChannelsProvider>
	);
}
