// An owner's two conversations, with a separate team host and device client.
// The real Work view supplies the personal conversation underneath this.
import { type ReactNode, useMemo, useSyncExternalStore } from "react";
import { TeamChannelsPane } from "@/components/team/TeamChannelsPane";
import { TeamChannelsMain } from "@/components/team/TeamChannelsMain";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import { conversationKey, type TeamPrincipal } from "@/lib/team/teamModel";
import { t } from "@/lib/i18n";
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

/** What this computer's backend finds in the reviewed answer: nothing, or in
 * `teammate-rules` a path, without the project's rules, which it can't read. */
export function teammateCheck(scene: string, place?: { kind: string }) {
	if (scene !== "teammate-rules") return { schemaVersion: 1 };
	throw place?.kind === "no_project"
		? { code: "cloud_task_private", details: { disposition: "terminal", findings: [{ kind: "home_path", line: 2 }] } }
		: { code: "project_redaction_unreadable", details: { disposition: "retry_same" } };
}

export async function teammateFixture(agentId: string, agentName: string, body: string, scene = "", answer = "") {
	const organization = "org-questions";
	const conversation = "questions";
	const channel = { agentId, agentName, organization, conversation };
	const joining = scene === "teammate-waiting" || scene === "teammate-link";
	const recipient = scene === "teammate-guest";
	const name = t("team.flows.inviteAgent.workspace", { owner: "Owner", agent: agentName });
	const people: TeamPrincipal[] = [
		{ kind: "person", id: "owner", name: "Owner", handle: "owner", role: "owner" },
		{ kind: "person", id: "guest", name: "Teammate", handle: "guest", role: "member" },
	];
	const host = createFakeTeamHost([{
		workspace: { id: organization, principal: recipient ? "guest" : "owner", founded: !recipient, manages: !recipient, name },
		people: joining ? people.slice(0, 1) : people,
		granted: joining ? ["conversation.create", "member.invite"] : ["organization.read", "member.revoke"],
		conversations: [{
			conversation: { id: conversation, name: agentName, kind: "channel", visibility: "private", lastSeq: joining ? 0 : 1 },
			members: joining ? ["owner"] : ["owner", "guest"], lastReadSeq: 0,
			granted: joining ? ["conversation.member.add"] : ["conversation.read", "message.post", "thread.reply"],
			messages: joining ? [] : [{
				id: "q1", conversation, author: "guest", createdAtMs: Date.now(), seq: 1,
				clientId: "first-question", mentions: [], body, replies: 0,
			}],
		}],
	}]);
	const store = createTeamClientStore(host.client);
	await store.start();
	if (recipient) {
		const key = conversationKey(organization, conversation);
		host.act(organization, "owner", { do: "post", conversation, thread: 1, clientId: "answer",
			target: { author: "guest", clientId: "first-question" }, mentions: [],
			body: `${t("work.teammate.source", { agent: agentName })}\n${answer}` });
		useChannelsView.getState().selectConversation(key);
		useChannelsView.getState().openPanel({ kind: "thread", conversation: key, root: 1 });
	} else await rememberAgentChannel(channel);
	const actions = channelsActions(store, host.client);
	const fake = createFakeTeamFlows("start", { onWorkspace() {}, onGone() {} });
	const expiresAtMs = Date.now() + 86_400_000;
	if (scene === "teammate-link") fake.actions.invite = async () => ({
		taken: true, link: "dure-team:1?i=example-only", expiresAtMs,
	});
	return { host, store, channel, stop: store.stop, actions, fake, scene, expiresAtMs, recipient };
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
	const { scene, expiresAtMs, recipient } = fixture;
	const snapshot = {
		...fake.getSnapshot(),
		...(scene === "teammate-waiting" && {
			invites: new Map([[organization, [{ key: "test", conversations: [fixture.channel.conversation], role: "member" as const, expiresAtMs }]]]),
			waiting: new Map([[organization, [{ principal: "guest", displayName: "Teammate", handle: "guest", role: "member" as const,
				stage: "ready" as const, expiresAtMs, looksLike: [] }]]]),
		}),
		workspaces: flowsWorkspaces(state.workspaces),
		hosted: [{ id: organization, name: "Questions", created: true, state: "active" as const, agentQuestions: true as const }],
	};
	return (
		<TeamChannelsProvider source={source}>
			{recipient ? (
				<>
					<TeamChannelsPane className="w-60 shrink-0 pt-1" />
					<TeamChannelsMain />
				</>
			) : <TeamFlowsProvider source={{ snapshot, actions: fake.actions }}>
				<JoinedChannels.Provider value={source}>{children}</JoinedChannels.Provider>
				<TeamFlowsDialogs />
			</TeamFlowsProvider>}
		</TeamChannelsProvider>
	);
}
