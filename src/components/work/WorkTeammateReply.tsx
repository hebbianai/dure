import { type ReactNode, useEffect, useRef } from "react";
import { Button } from "@/components/ui/button";
import { visibleTeammateText } from "@/lib/work/teammateText";
import { t } from "@/lib/i18n";
import { openTeamConversation } from "@/lib/team/openTeamConversation";
import {
	type ConversationKey, conversationOf, type PrincipalId, type TeamChannelsActions,
	type TeamChannelsSnapshot, type TeamMessage, type TeamUnsent,
} from "@/lib/team/teamModel";

/** A retained reply belongs to the thread's existing retry controls. Only
 * the owner's signed reply proves it went through after a lost response. */
export function WorkTeammateReply({
	team, conversation, question, owner, clientId, sent, onSent, children,
}: {
	team: {
		snapshot: Pick<TeamChannelsSnapshot, "messages" | "unsent" | "refused">;
		actions: Pick<TeamChannelsActions, "show">;
	};
	conversation: ConversationKey;
	question: TeamMessage;
	owner: PrincipalId;
	clientId: string;
	sent?: { clientId: string; expected: string; received?: TeamMessage };
	onSent(): void;
	children: ReactNode;
}) {
	const { actions, snapshot } = team;
	const root = question.threadRoot ?? question.seq;
	useEffect(() => actions.show(conversation, root), [actions, conversation, root]);
	const attempt = sent?.clientId === clientId ? sent : undefined;
	const received = attempt?.received ?? snapshot.messages.get(conversation)?.find((message) =>
		message.threadRoot === root && message.seq > question.seq && message.conversation === question.conversation &&
		message.clientId === clientId && message.author === owner && message.shownAs === "signed");
	const matchesDraft = received !== undefined && received.body === attempt?.expected;
	const confirmed = useRef<string>(undefined);
	useEffect(() => {
		if (!matchesDraft || confirmed.current === clientId) return;
		confirmed.current = clientId;
		onSent();
	}, [matchesDraft, clientId, onSent]);
	if (matchesDraft) return null;
	if (received) return (
		<div className="grid gap-2 text-xs wrap-anywhere">
			<p role="status" className="m-0 text-status-warn">{t("work.teammate.received")}</p>
			<p className="m-0 select-text whitespace-pre-wrap">{visibleTeammateText(received.body)}</p>
			<Button type="button" size="xs" variant="outline" onClick={onSent}>{t("common.done")}</Button>
		</div>
	);
	const matches = (change: TeamUnsent) =>
		change.change === "post" && change.thread === root && change.message === clientId;
	const pending = snapshot.unsent?.get(conversation)?.some(matches);
	const refused = snapshot.refused?.get(conversation)?.some(matches);
	if (!pending && !refused) return children;
	return (
		<div className="flex shrink-0 items-center gap-2 border-b px-4 py-2 text-xs">
			<span role="status">{t(pending ? "team.notice.notSent" : "team.unsent.refused")}</span>
			<Button type="button" size="xs" variant="outline"
				onClick={() => openTeamConversation({ ...conversationOf(conversation), thread: root })}>
				{t("team.thread.title")}
			</Button>
		</div>
	);
}
