import { Check } from "lucide-react";
import { useState } from "react";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { t } from "@/lib/i18n";
import { principalNames } from "@/lib/team/principalLine";
import type { DecisionAnswerProjection } from "@/lib/interactions/interactionProjection";
import { principalName, type TeamMessage, type TeamQuestion as Question } from "@/lib/team/teamModel";
import { cn } from "@/lib/utils";

function mayAnswer(question: Question, viewer: string, members: readonly string[]) {
	return question.answerers === "members"
		? members.includes(viewer)
		: question.answerers.includes(viewer);
}

/** A question an agent asked with options (design 9.5): the options as
 * choices, one click for a single choice; who may answer when the reader
 * may not; and, once answered, the answer and who gave it. An answer is
 * information for the agent, never a permission. */
export function TeamQuestion({ message }: { message: TeamMessage }) {
	const { snapshot, actions } = useTeamChannels();
	const question = message.question;
	const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
	const [text, setText] = useState("");
	const [busy, setBusy] = useState(false);
	if (!question) return null;
	const members = snapshot.members[message.conversation] ?? [];
	const allowed =
		!question.answer && mayAnswer(question, snapshot.viewer, members);
	const send = (value: DecisionAnswerProjection) => {
		setBusy(true);
		void actions
			.answer(message.conversation, message.seq, value)
			.finally(() => setBusy(false));
	};
	const { response, answer } = question;
	const chosen =
		answer?.value.kind === "select" ? new Set(answer.value.optionIds) : picked;
	const by = answer && principalName(snapshot.directory, answer.by);
	const note = answer
		? answer.value.kind === "text"
			? t("team.question.answeredText", { name: by ?? "", answer: answer.value.value })
			: t("team.question.answered", { name: by ?? "" })
		: allowed
			? undefined
			: question.answerers === "members"
				? t("team.question.membersAnswer")
				: t("team.question.onlyAnswerers", {
						names: principalNames(snapshot.directory, question.answerers),
					});

	return (
		<div className="flex flex-col gap-1.5 pt-0.5">
			{response.kind === "select" ? (
				<div
					role="group"
					aria-label={t("team.question.options")}
					className="flex flex-wrap gap-1.5"
				>
					{response.options.map((option) => {
						const on = chosen.has(option.id);
						const single = response.maxSelections === 1;
						return (
							<Button
								key={option.id}
								type="button"
								size="xs"
								variant="outline"
								aria-pressed={on}
								disabled={!allowed || busy}
								title={option.descriptionMarkdown}
								className={cn(
									"max-w-full font-normal disabled:opacity-100",
									on && "border-foreground/40 bg-glass-tint-selected text-foreground",
									!on && !allowed && "text-muted-foreground",
								)}
								onClick={() => {
									if (single) {
										send({ kind: "select", optionIds: [option.id] });
										return;
									}
									const next = new Set(picked);
									if (on) next.delete(option.id);
									else next.add(option.id);
									setPicked(next);
								}}
							>
								{on && answer && <Check aria-hidden="true" />}
								<span className="truncate">{option.label}</span>
							</Button>
						);
					})}
					{allowed && response.maxSelections > 1 && (
						<Button
							type="button"
							size="xs"
							disabled={
								busy ||
								picked.size < Math.max(1, response.minSelections) ||
								picked.size > response.maxSelections
							}
							onClick={() => send({ kind: "select", optionIds: [...picked] })}
						>
							{t("team.question.send")}
						</Button>
					)}
				</div>
			) : allowed ? (
				<form
					className="flex max-w-md gap-1.5"
					onSubmit={(event) => {
						event.preventDefault();
						if (text.trim()) send({ kind: "text", value: text });
					}}
				>
					<Input
						value={text}
						maxLength={response.maxBytes}
						aria-label={t("team.question.answerLabel")}
						onChange={(event) => setText(event.target.value)}
					/>
					<Button type="submit" size="sm" disabled={busy || !text.trim()}>
						{t("team.question.send")}
					</Button>
				</form>
			) : null}
			{note && <p className="m-0 text-meta text-muted-foreground">{note}</p>}
		</div>
	);
}
