import { useContext, useEffect, useLayoutEffect, useRef, useState } from "react";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { JoinedChannels } from "@/components/team/TeamClientSource";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { useFlowRequest, useFollowWaiting, useOptionalTeamFlows, useTeamFlows } from "@/components/team/flows/TeamFlowsContext";
import { Button } from "@/components/ui/button";
import { WorkTeammateQuestion } from "@/components/work/WorkTeammateQuestion";
import { t } from "@/lib/i18n";
import { forgetAgentChannel, rememberAgentChannel, useAgentChannel } from "@/lib/team/agentChannels";
import { useTeamFlowsView } from "@/lib/team/flows/flowsViewStore";
import { conversationKey, conversationOf, dmPartner, type ConversationKey } from "@/lib/team/teamModel";
import { confirmTeammateQuestion, nextTeammateQuestion, proposedAnswer, questionPair, questionPostId } from "@/lib/work/teammateQuestions";
import { visibleTeammateText } from "@/lib/work/teammateText";

interface Destination {
	agentId: string;
	conversation: ConversationKey;
}

/** This is the personal Work conversation. The guest can only see the
 * separate workspace whose invite the owner made here. */
export function WorkTeammateQuestions(props: Destination) {
	const flows = useOptionalTeamFlows();
	const enabled = useContext(JoinedChannels);
	if (!enabled || !flows) return null;
	return flows.snapshot.hosted.map(({ id, created, state }) => created && state === "active" && (
		<HostedQuestions key={id} {...props} organization={id} />
	));
}

function HostedQuestions({ agentId, conversation, organization }: Destination & { organization: string }) {
	const channel = useAgentChannel(organization);
	const team = useContext(JoinedChannels);
	const personal = useTeamChannels();
	const flows = useTeamFlows();
	const { busy, notice, run } = useFlowRequest();
	const { snapshot } = personal;
	const place = conversationOf(conversation);
	const direct = snapshot.conversations.get(place.organization)?.find((entry) => entry.key === conversation);
	const partner = direct && dmPartner(snapshot, direct.conversation);
	const attached = channel?.agentId === agentId && partner?.kind === "agent" && partner.owner === snapshot.viewer &&
		partner.agentId === agentId && direct?.granted.includes("message.post") && !direct.placeNotice;
	const key = attached ? conversationKey(organization, channel.conversation) : undefined;
	const show = team?.actions.show;
	const workspace = flows.snapshot.workspaces.find((entry) => entry.id === organization);
	const waiting = flows.snapshot.waiting.get(organization);
	const inviting = waiting?.length || flows.snapshot.invites.get(organization)?.length;
	useFollowWaiting(attached && inviting && workspace?.members.length === 1 ? organization : undefined);
	useEffect(() => key && show?.(key), [key, show]);
	const pair = channel && team && attached && questionPair(channel, flows.snapshot, team.snapshot);
	const question = pair && nextTeammateQuestion(team?.snapshot.messages.get(pair.key) ?? [], pair.guest.principal, channel?.through);
	const id = question && channel && questionPostId(channel, question);
	const [asked, setAsked] = useState<string>();
	// An edit, removal, view switch or change of recipient during a fresh
	// read cancels the press. Only the exact preview the owner saw may go.
	const reply = id && partner && proposedAnswer(snapshot.messages.get(conversation) ?? [], snapshot.viewer, partner.id, id);
	const answer = reply ? reply.answer : undefined;
	const current = useRef<symbol | undefined>(undefined);
	useLayoutEffect(() => {
		current.current = Symbol();
		return () => { current.current = undefined; };
	}, [question, answer]);
	if (!attached || !team || !key || !channel) return null;
	if (waiting?.length) return (
		<Button type="button" variant="outline" size="xs"
			onClick={() => useTeamFlowsView.getState().open({ kind: "waiting", organization })}>
			{t("team.flows.waiting.title", { name: channel.agentName })}
		</Button>
	);
	if (!pair) return null;
	const { owner, guest } = pair;
	const name = visibleTeammateText(guest.displayName);
	const remove = () => run(
		() => flows.actions.removeMember(organization, guest.principal),
		() => forgetAgentChannel(organization),
	);
	const done = () => {
		if (!question) return;
		void rememberAgentChannel({ ...channel, through: question.seq });
		void team.actions.markRead(key, question.seq);
	};
	const post = async (body: string, toAgent: boolean) => {
		const stale = { taken: false, notice: { reason: "unknown_message" } } as const;
		if (!question || !id) return stale;
		const press = current.current;
		const checked = await confirmTeammateQuestion(team.client, channel, owner.principal, question);
		if (!checked.taken) return checked;
		if (!press || press !== current.current) return stale;
		const draft = { clientId: toAgent ? id : `reply-${id}`, body, mentions: [], files: [] };
		const result = toAgent
			? await personal.actions.post(conversation, draft)
			: await team.actions.post(key, draft, question.seq);
		if (result.taken) {
			if (toAgent) setAsked(id);
			else done();
		}
		return result;
	};
	return (
		<>
			<div className="flex shrink-0 items-center justify-end gap-2 px-3 py-1 text-xs">
				{notice && <TeamInlineNotice notice={notice} />}
				<Button type="button" variant="ghost" size="xs" disabled={busy} onClick={() => void remove()}>
					{t("team.flows.inviteAgent.stop", { name })}
				</Button>
			</div>
			{question && reply && !busy && (
				<WorkTeammateQuestion
					key={JSON.stringify([id, question.author, question.clientId, question.body])}
					agentName={channel.agentName}
					teammate={name}
					question={question.body}
					asked={asked === id || reply.asked}
					answer={reply.answer}
					onAsk={(body) => post(body, true)}
					onSend={(body) => post(body, false)}
					onDismiss={done}
				/>
			)}
		</>
	);
}
