import { Check } from "lucide-react";
import { Fragment, useId, useState } from "react";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamKeepDecided } from "@/components/team/TeamDecisions";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { usePlaceNotice } from "@/components/team/useChannelsSelection";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { t } from "@/lib/i18n";
import { answerFitsResponse } from "@/lib/interactions/interactionProjection";
import { askNoteKey, fieldsAnswer, keptFor, settledAnswer, withinFieldBytes } from "@/lib/team/askCard";
import {
	type ConversationKey,
	conversationOf,
	type TeamAnswerGiven,
	type TeamAnswerValue,
	type TeamAskField,
	type TeamAskResponse,
	type TeamMessage,
	type TeamNotice,
} from "@/lib/team/teamModel";
import { settle } from "@/lib/team/teamNotices";
import { cn } from "@/lib/utils";

type Select = Extract<TeamAskResponse, { kind: "select" }>;

/** Outcomes whose post may still reach the host: it is kept and sent again,
 * or it went and wasn't confirmed. */
const KEPT: ReadonlySet<string> = new Set(["not_sent", "not_confirmed"]);

/** Whether the card takes an answer now, and how it sends one. */
interface Answering {
	allowed: boolean;
	off: boolean;
	send: (value: TeamAnswerGiven) => void;
}

/** The button that sends a card's answer, on its own line under the card:
 * primary once there is an answer to send. */
function SendAnswer({ disabled, onClick }: { disabled: boolean; onClick?: () => void }) {
	return (
		<Button
			type={onClick ? "button" : "submit"}
			size="xs"
			wrap
			className="self-start text-[length:inherit] leading-[inherit]"
			disabled={disabled}
			onClick={onClick}
		>
			{t("team.question.send")}
		</Button>
	);
}

function Choices({
	response,
	settled,
	answering: { allowed, off, send },
}: {
	response: Select;
	settled: TeamAnswerValue | undefined;
	answering: Answering;
}) {
	const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
	const chosen = settled?.kind === "select" ? new Set(settled.optionIds) : picked;
	const single = response.maxSelections === 1;
	return (
		<div className="flex flex-col gap-2">
			<div role="group" aria-label={t("team.question.options")} className="flex flex-wrap gap-1.5">
				{response.options.map((option) => {
					const on = chosen.has(option.id);
					return (
						<Button
							key={option.id}
							type="button"
							size="xs"
							wrap
							variant="outline"
							aria-pressed={on}
							disabled={!allowed || off}
							title={option.descriptionMarkdown}
							className={cn(
								"text-[length:inherit] leading-[inherit] font-normal disabled:opacity-100",
								on &&
									"border-foreground/40 bg-glass-tint-selected text-foreground dark:border-foreground/40 dark:bg-glass-tint-selected",
								!on && (!allowed || off) && "text-muted-foreground",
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
							{on && settled && <Check aria-hidden="true" />}
							{option.label}
						</Button>
					);
				})}
			</div>
			{allowed && !single && (
				<SendAnswer
					disabled={off || !answerFitsResponse({ kind: "select", optionIds: [...picked] }, response)}
					onClick={() => send({ kind: "select", optionIds: [...picked] })}
				/>
			)}
		</div>
	);
}

function Fields({
	fields,
	settled,
	answering: { allowed, off, send },
}: {
	fields: readonly TeamAskField[];
	settled: TeamAnswerValue | undefined;
	answering: Answering;
}) {
	const id = useId();
	const [typed, setTyped] = useState<Readonly<Record<string, string>>>({});
	const given = settled?.kind === "fields" ? new Map(settled.values.map((entry) => [entry.id, entry.value])) : undefined;
	const answer = fieldsAnswer(fields, typed);
	return (
		<form
			className="flex max-w-md flex-col gap-2"
			onSubmit={(event) => {
				event.preventDefault();
				if (answer && allowed && !off) send(answer);
			}}
		>
			{fields.map((field, index) => (
				<div key={field.id} className="flex flex-col gap-1">
					<Label htmlFor={`${id}-${index}`} className="text-[length:inherit] leading-[inherit] font-normal text-muted-foreground">
						{field.label}
					</Label>
					<Input
						id={`${id}-${index}`}
						value={given?.get(field.id) ?? typed[field.id] ?? field.value ?? ""}
						className="h-auto min-h-7 text-[length:inherit] leading-[inherit]"
						disabled={!allowed || off}
						onChange={(event) => setTyped({ ...typed, [field.id]: withinFieldBytes(event.target.value) })}
					/>
				</div>
			))}
			{allowed && <SendAnswer disabled={off || !answer} />}
		</form>
	);
}

/** The line on a permission card from a server's agent: the leave it asks is
 * for that server, named as the person calls it. A line breaks only between
 * the name's words, so no word of it is cut. */
function AsksOn({ server }: { server: string }) {
	const [before = "", ...after] = t("team.question.permissionOn", { server: "\u0000" }).split("\u0000");
	return (
		<p className="m-0 text-muted-foreground">
			{before}
			{server.split(" ").map((word, at) => (
				// A word may repeat, and words never reorder: its place is its key.
				<Fragment key={at}>
					{at > 0 && " "}
					<span className="whitespace-nowrap">{word}</span>
				</Fragment>
			))}
			{after.join("")}
		</p>
	);
}

/** The card under an agent's question (#2651): its choices, one click for a
 * single one, or its fields, filled in and sent at once; once settled, what
 * was chosen or filled in. Only the person it asks answers it, and only
 * from the card; a form this build can't draw shows its words and that a
 * newer Dure can answer. An answer is information for the agent, never a
 * permission; one chosen or filled in can be kept for the project (#2846).
 * A server agent's question that asks leave says which server it is for. */
export function TeamAsk({ conversation, message }: { conversation: ConversationKey; message: TeamMessage }) {
	const { snapshot, actions } = useTeamChannels();
	const [busy, setBusy] = useState(false);
	// An answer the host took, or keeps to send again, is the answer: a
	// second one would only be refused as settled.
	const [sent, setSent] = useState(false);
	const [notice, setNotice] = useState<TeamNotice>();
	const closed = usePlaceNotice(conversation) === "closed";
	const ask = message.ask;
	if (!ask?.response) return null;
	const { response } = ask;
	const settled = settledAnswer(ask, message.seq, snapshot.messages.get(conversation));
	const note = askNoteKey(ask, settled);
	const answering: Answering = {
		allowed: ask.state === "open" && message.author !== snapshot.viewer,
		off: busy || sent || closed,
		send: (value) => {
			setBusy(true);
			void settle(() => actions.answer(conversation, message.seq, value)).then((outcome) => {
				setBusy(false);
				setSent(outcome.taken || KEPT.has(outcome.notice?.reason ?? ""));
				setNotice(outcome.notice);
			});
		},
	};
	const value = settled === "words" ? undefined : settled;
	// Only the person it asked keeps what they answered.
	const project = message.author === snapshot.viewer ? undefined : keptFor(ask, settled);
	const { organization } = conversationOf(conversation);
	const server = ask.permission ? snapshot.organizations.find((each) => each.id === organization)?.server : undefined;
	return (
		<div data-slot="team-ask" className="flex flex-col gap-1.5 pt-0.5">
			{response.kind === "select" && <Choices response={response} settled={value} answering={answering} />}
			{response.kind === "fields" && <Fields fields={response.fields} settled={value} answering={answering} />}
			{server !== undefined && <AsksOn server={server} />}
			{note && <p className="m-0 text-muted-foreground">{t(note)}</p>}
			{notice && <TeamInlineNotice notice={notice} />}
			{project && <TeamKeepDecided conversation={conversation} seq={message.seq} project={project} />}
		</div>
	);
}
