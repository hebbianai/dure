import { PermissionFiles } from "@/components/agents/chat/PermissionFiles";
import { presentPendingAnswer } from "@/lib/agents/chat/agentPendingPresentation";
import type { AgentTimelineItemBodyV1 } from "@/lib/agents/chat/agentConversationContract";
import { messageLang, t } from "@/lib/i18n";

/** A request the person answered, with what it asked. */
export function AnsweredRequestRow({
	body,
}: {
	body: Extract<AgentTimelineItemBodyV1, { type: "pending_answer" }>;
}) {
	const answer = presentPendingAnswer(body.request.request, body.answer);
	return (
		<div className="w-full whitespace-pre-wrap break-words">
			<p className="text-muted-foreground">
				{answer.reconnect && answer.decision === "allow"
					? t("agents.chat.answer.reconnected", { connector: answer.reconnect })
					: t(
							answer.decision === "allow"
								? "agents.chat.answer.allowed"
								: answer.decision === "deny"
									? "agents.chat.answer.declined"
									: "agents.chat.answer.delivered",
						)}
			</p>
			{answer.reconnect && answer.decision !== "allow" && (
				<p data-selectable>
					{t("agents.chat.reconnect.title", { connector: answer.reconnect })}
				</p>
			)}
			{answer.permission && (
				<p
					data-selectable
					lang={messageLang(answer.permission.description ?? "")}
				>
					{[
						answer.permission.title,
						answer.permission.description,
						answer.permission.blockedPath,
					]
						.filter(Boolean)
						.join("\n")}
				</p>
			)}
			{answer.permission?.files && (
				<PermissionFiles files={answer.permission.files} />
			)}
			{answer.questions.map((question, index) => (
				<dl key={`${index}:${question.question}`} className="mt-1">
					<dt
						data-selectable
						lang={messageLang(question.question)}
						className="text-muted-foreground"
					>
						{question.question}
					</dt>
					<dd
						data-selectable
						lang={
							question.answer == null ? undefined : messageLang(question.answer)
						}
					>
						{question.answer ?? t("agents.chat.answer.sensitiveHidden")}
					</dd>
				</dl>
			))}
		</div>
	);
}
