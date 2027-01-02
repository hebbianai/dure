import { type ContextType, useContext, useEffect, useLayoutEffect, useRef, useState } from "react";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { JoinedChannels } from "@/components/team/TeamClientSource";
import { useOptionalTeamFlows, useTeamFlows } from "@/components/team/flows/TeamFlowsContext";
import { WorkTeammateAccess } from "@/components/work/WorkTeammateAccess";
import { WorkTeammateQuestion } from "@/components/work/WorkTeammateQuestion";
import { WorkTeammateReply } from "@/components/work/WorkTeammateReply";
import { type AgentChannel, rememberAgentChannel, useAgentChannelSetup } from "@/lib/team/agentChannels";
import { questionPostId } from "@/lib/team/client/questionPost";
import { conversationKey, conversationOf, dmPartner, type ConversationKey, type TeamMessage } from "@/lib/team/teamModel";
import { openQuestions } from "@/lib/work/openQuestions";
import {
	confirmTeammateQuestion, type IncomingQuestion, nextTeammateQuestion, proposedAnswer, questionPair, readPostedAnswer, stillLinked,
} from "@/lib/work/teammateQuestions";

interface Destination {
	agentId: string;
	conversation: ConversationKey;
	asking?: number;
}

type Joined = NonNullable<ContextType<typeof JoinedChannels>>;

/** The guest can only see the separate workspace whose invite the owner
 * made here. The agent belongs to the owner's local personal conversation. */
export function WorkTeammateQuestions({ agentId, conversation, asking }: Destination) {
	const flows = useOptionalTeamFlows();
	const team = useContext(JoinedChannels);
	const { snapshot } = useTeamChannels();
	if (!team || !flows) return null;
	const place = conversationOf(conversation);
	const direct = snapshot.conversations.get(place.organization)?.find((entry) => entry.key === conversation);
	const partner = direct && dmPartner(snapshot, direct.conversation);
	if (partner?.kind !== "agent" || partner.owner !== snapshot.viewer || partner.agentId !== agentId ||
		!direct?.granted.includes("message.post") || direct.placeNotice) return null;
	return (
		<div className="max-h-[56%] min-w-0 shrink-0 overflow-y-auto empty:hidden">
			{flows.snapshot.hosted.map(({ id, created, state }) => created && state === "active" && (
				<HostedQuestions key={id} organization={id} agentId={agentId} conversation={conversation}
					agent={partner.id} team={team} asking={asking} />
			))}
		</div>
	);
}

function HostedQuestions({ organization, agentId, ...props }: Destination & {
	organization: string;
	agent: string;
	team: Joined;
}) {
	const link = useAgentChannelSetup(organization);
	const channel = link?.agentId === agentId ? link : undefined;
	const flows = useTeamFlows();
	const key = channel && "conversation" in channel ? conversationKey(organization, channel.conversation) : undefined;
	const { show } = props.team.actions;
	useEffect(() => key && show(key), [key, show]);
	if (!channel) return null;
	if (!("conversation" in channel)) return <WorkTeammateAccess channel={channel} />;
	const pair = questionPair(channel, flows.snapshot, props.team.snapshot);
	return (
		<WorkTeammateAccess channel={channel} guest={pair?.guest}>
			{pair && <Review key={JSON.stringify([pair.guest.principal, channel.through])}
				channel={channel} pair={pair} {...props} />}
		</WorkTeammateAccess>
	);
}

function Review({ conversation, asking, agent, team, channel, pair }: {
	conversation: ConversationKey;
	asking?: number;
	agent: string;
	team: Joined;
	channel: AgentChannel;
	pair: NonNullable<ReturnType<typeof questionPair>>;
}) {
	const personal = useTeamChannels();
	const { key, owner, guest, lastSeq, unread } = pair;
	const { client, actions } = team;
	const { snapshot } = personal;
	const [seen, setSeen] = useState<IncomingQuestion>();
	const [asked, setAsked] = useState<string>();
	const [sending, setSending] = useState<{ clientId: string; expected: string; received?: TeamMessage }>();
	const { organization, agentId, agentName, conversation: room, through } = channel;
	const changes = team.snapshot.messages.get(key);
	useEffect(() => {
		let current = true;
		const link = { organization, agentId, agentName, conversation: room, through };
		void nextTeammateQuestion(client, link, guest.principal, lastSeq).then((next) => {
			if (!current) return;
			setSeen(next ?? undefined);
			// A reply posted while the root was unread is itself counted.
			if (next === null && unread && lastSeq) void actions.markRead(key, lastSeq);
		}, () => { if (current) setSeen(undefined); });
		return () => { current = false; };
	}, [client, organization, agentId, agentName, room, through, guest.principal, lastSeq, changes, unread, key, actions]);
	const question = seen?.question;
	const id = question && questionPostId(channel, question);
	const messages = snapshot.messages.get(conversation) ?? [];
	const reply = id && proposedAnswer(messages, snapshot.viewer, agent, id);
	const blocked = !!asking || openQuestions(messages).length > 0;
	// An owner may reopen a busy agent after the prompt has left its latest page.
	const earlier = snapshot.earlier?.has(conversation) && reply && !reply.asked &&
		question && messages[0]?.createdAtMs >= question.createdAtMs ? messages[0].seq : undefined;
	const { showEarlier } = personal.actions;
	useEffect(() => {
		if (earlier) void showEarlier(conversation);
	}, [conversation, earlier, showEarlier]);
	// The press belongs to this exact review, including the person named
	// above it. Removing access unmounts this component before the request.
	const current = useRef<symbol | undefined>(undefined);
	const revision = JSON.stringify([id, question?.body, seen?.root.body, guest.displayName, reply, blocked]);
	useLayoutEffect(() => {
		current.current = Symbol();
		return () => { current.current = undefined; };
	}, [revision]);
	if (!seen || !question || !id || !reply || earlier) return null;
	const done = () => {
		if (!stillLinked(channel, question.seq)) return;
		void rememberAgentChannel({ ...channel, through: question.seq }).then((saved) => {
			if (saved) void actions.markRead(key, question.seq);
		});
	};
	const post = async (body: string, toAgent: boolean) => {
		const stale = { taken: false, notice: { reason: "unknown_message" } } as const;
		const press = current.current;
		const checked = await confirmTeammateQuestion(client, channel, owner.principal, seen);
		if (!checked.taken) return checked;
		if (!press || press !== current.current || (toAgent && blocked)) return stale;
		const draft = { clientId: toAgent ? id : `reply-${id}`, body, mentions: [], files: [] };
		if (toAgent) {
			const result = await personal.actions.post(conversation, draft);
			if (result.taken) setAsked(id);
			return result;
		}
		const outcome = await actions.post(key, draft, seen.root).catch(() => ({
			taken: false, notice: { reason: "unavailable" },
		} as const));
		const received = await readPostedAnswer(client, channel, question, owner.principal, draft.clientId)
			.catch(() => undefined);
		setSending({ clientId: draft.clientId, expected: body, received });
		if (!outcome.taken || received) return outcome;
		return { taken: false, notice: { reason: "not_confirmed" } } as const;
	};
	return (
		<WorkTeammateReply team={team} conversation={key} question={question} owner={owner.principal}
			clientId={`reply-${id}`} sent={sending} onSent={done}>
			<WorkTeammateQuestion
				key={JSON.stringify([id, question.author, question.clientId, question.body])}
				agentName={channel.agentName}
				teammate={guest.displayName}
				question={question.body}
				follows={question.threadRoot !== undefined ? seen.root.body : undefined}
				blocked={blocked}
				asked={asked === id || reply.asked}
				answer={reply.answer}
				combined={reply.combined}
				posts={reply.posts}
				onAsk={(body) => post(body, true)}
				onSend={(body) => post(body, false)}
				onDismiss={done}
			/>
		</WorkTeammateReply>
	);
}
