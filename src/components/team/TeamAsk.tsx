import { Check } from "lucide-react";
import { type ReactNode, useEffect, useId, useReducer, useState } from "react";
import { useNowTick } from "@/components/spaces/useNowTick";
import { SecretForm } from "@/components/team/SecretForm";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamKeepDecided } from "@/components/team/TeamDecisions";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { usePlaceNotice } from "@/components/team/useChannelsSelection";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { InsetPanel } from "@/components/ui/inset-panel";
import { Segmented } from "@/components/ui/segmented";
import { Label } from "@/components/ui/label";
import { WholeWords } from "@/components/ui/whole-words";
import { t, tAround } from "@/lib/i18n";
import { answerFitsResponse } from "@/lib/interactions/interactionProjection";
import {
	answerTimes,
	askNoteKey,
	askOtherwise,
	askTakesAnswer,
	fieldsAnswer,
	heldView,
	keptFor,
	secretCardView,
	secretSourceText,
	settledAnswer,
	withinFieldBytes,
} from "@/lib/team/askCard";
import {
	type ConversationKey,
	conversationOf,
	type TeamAnswerGiven,
	type TeamAnswerValue,
	type TeamAsk as TeamAskState,
	type TeamAskField,
	type TeamAskResponse,
	type SentSecret,
	type TeamHeldSecret,
	type TeamMessage,
	type TeamNotice,
	type TeamOutcome,
	type TeamSecretActions,
} from "@/lib/team/teamModel";
import { settle } from "@/lib/team/teamNotices";
import { whenShown } from "@/lib/team/direct/secretEnds";
import { clockTime, formatMoment, momentLabel } from "@/lib/ui/moment";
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

type SecretResponse = Extract<TeamAskResponse, { kind: "secret" }>;

/** How a value given ended, or where it stands, in words. */
const SECRET_NOTE = {
	used: "team.secret.used",
	released: "team.secret.released",
	takenBack: "team.secret.takenBack",
	timeUp: "team.secret.timeUp",
	expired: "team.secret.expired",
	declined: "team.secret.declined",
	given: "team.secret.given",
	gone: "team.secret.gone",
} as const;

function ReleasedAt({ atMs, nowMs }: { atMs: number; nowMs: number }) {
	const [before, after] = tAround("team.secret.releasedAt", "time");
	return (
		<>
			{before}
			<time className="tabular-nums" dateTime={new Date(atMs).toISOString()}>
				{momentLabel(atMs, nowMs)}
			</time>
			{after}
		</>
	);
}

/** Where a value can't be given from here: in Work on the computer the
 * agent's backend runs on, named whole as the person calls it where this
 * app knows the name. */
function GiveItOn({ computer }: { computer: string | undefined }) {
	if (computer === undefined) return <p className="m-0 text-muted-foreground">{t("team.secret.elsewhereUnnamed")}</p>;
	const [before, after] = tAround("team.secret.elsewhere", "computer");
	return (
		<p className="m-0 text-muted-foreground">
			{before}
			<WholeWords text={computer} />
			{after}
		</p>
	);
}

/** A line whose words hold `code` at `slot`, drawn as code and kept whole
 * where it can be: the words around it are the reader's language. */
function WithCode({ words, slot, code, vars }: { words: string; slot: string; code: string; vars?: Record<string, string> }) {
	const [before, after] = tAround(words, slot, vars);
	return (
		<p className="m-0 text-muted-foreground">
			{before}
			<code className="font-mono break-all whitespace-pre-wrap text-foreground">{code}</code>
			{after}
		</p>
	);
}

function SecretSource({ phone, label }: { phone?: string; label?: string }) {
	const source = secretSourceText(phone, t);
	return label === undefined
		? <p className="m-0 text-muted-foreground break-all">{source}</p>
		: <WithCode words="team.secret.labeledSource" slot="label" code={label} vars={{ source }} />;
}

/** What this computer's backend holds of the card at `seq`: read as the
 * card shows, after each change made from it, each time the conversation
 * refreshes, and once the deadline passes. `none`: it holds
 * nothing of this card. */
function useHeldSecret(
	secrets: TeamSecretActions | undefined,
	conversation: ConversationKey,
	seq: number,
	heard: readonly TeamMessage[] | undefined,
	offered: boolean,
) {
	const [sent, setSent] = useState<SentSecret>();
	const [stale, setStale] = useState(false);
	const [held, setHeld] = useState<TeamHeldSecret | "none">();
	const [nowMs, setNowMs] = useState(() => Date.now());
	const [reads, readAgain] = useReducer((count: number) => count + 1, 0);
	useEffect(() => {
		if (!secrets) return;
		let current = true;
		const read = async () => {
			if (offered) {
				const offer = await secrets.sent?.(conversation, seq);
				if (!current) return;
				setStale(!offer);
				if (!offer) return;
				setSent(offer);
				setHeld(offer.held);
			} else {
				const cards = await secrets.held(conversation, seq);
				if (!current) return;
				setStale(cards === undefined);
				if (!cards) return;
				setHeld(cards.find((card) => card.seq === seq) ?? "none");
			}
			setNowMs(Date.now());
		};
		void read();
		return () => {
			current = false;
		};
	}, [secrets, conversation, seq, heard, reads, offered]);
	const untilMs = held !== undefined && held !== "none" && held.state === "held" ? held.untilMs : undefined;
	useEffect(() => {
		if (untilMs === undefined) return;
		const timer = window.setTimeout(
			() => {
				setNowMs(Date.now());
				readAgain();
			},
			// A missed deadline read gets one retry when the status turns
			// unknown. Further failures wait for the conversation to refresh.
			Math.max(0, untilMs - Date.now()) + (stale ? 2_000 : 1_000),
		);
		return () => window.clearTimeout(timer);
	}, [untilMs, stale]);
	return { held, sent, stale, nowMs, readAgain };
}

function untilTime(ms: number) {
	return formatMoment("secretUntil", { dateStyle: "medium", timeStyle: "short" }, ms);
}

/** Keep an admitted form mounted across a refresh while there is still room. */
function AnswerSecret({ check, conversation, seq, heard, decline, agent, children }: {
	agent: string;
	check?: TeamSecretActions["check"];
	conversation: ConversationKey;
	seq: number;
	heard?: readonly TeamMessage[];
	decline: Answering;
	children: (ready: boolean, deadline?: number) => ReactNode;
}) {
	const [room, setRoom] = useState<TeamOutcome<{ nowMs?: number; received: number }>>();
	const [choice, choose] = useState<{ local: string; at: number }>();
	const tick = useNowTick(choice !== undefined);
	const [tries, retry] = useReducer((n: number) => n + 1, 0);
	useEffect(() => {
		if (!check) return;
		let current = true;
		void settle(() => check(conversation, seq)).then((result) => { if (current) setRoom(result.taken ? { ...result, received: Date.now() } : result); });
		return () => { current = false; };
	}, [check, conversation, seq, heard, tries]);
	if (!check || room?.taken) {
		if (!room?.taken || room.nowMs === undefined) return children(choice === undefined);
		const preview = room.nowMs;
		const backendTime = (at: number) => preview + Math.max(0, at - room.received);
		const { min, max, deadline } = answerTimes(backendTime(tick), choice?.local, choice?.at);
		return <>
			<p className="m-0 text-muted-foreground">{t("team.secret.restart")}</p>
			<Segmented
				variant="pills" size="sm"
				aria-label={t("team.secret.give")}
				value={choice === undefined ? "once" : "until"}
				options={[{ value: "once", label: t("team.secret.once") }, { value: "until", label: t("team.secret.until") }]}
				onChange={(value) => {
					const at = backendTime(Date.now());
					choose(value === "until" ? choice ?? { local: answerTimes(at).initial, at } : undefined);
				}}
			/>
			{choice !== undefined && <>
				<Input type="datetime-local" aria-label={t("team.secret.until")} min={min} max={max}
					value={choice.local} onChange={(event) => choose({ local: event.target.value, at: backendTime(Date.now()) })} />
				<p className="m-0" role="status">{deadline === undefined ? t("team.secret.invalidTime")
					: t("team.secret.untilFor", { agent, time: untilTime(deadline) })}</p>
			</>}
			{children(choice === undefined || deadline !== undefined, deadline)}
		</>;
	}
	return <>
		{room ? <TeamInlineNotice notice={room.notice} /> : t("common.loading")}
		<div className="flex flex-wrap gap-1.5">
			{room && <Button type="button" size="xs" variant="outline" disabled={decline.off} onClick={retry}>{t("common.retry")}</Button>}
			<Button type="button" size="xs" variant="outline" disabled={decline.off} onClick={() => decline.send({ kind: "secret", given: false })}>
				{t("team.secret.decline")}
			</Button>
		</div>
	</>;
}

/** The card of a value an agent's command asks for (#2843): the command
 * and its folder exactly, a masked box for the value with Give once and
 * Decline, and once given, where it stands, with Take it back while it is
 * held. The value goes to this computer's backend alone, which tells the
 * agent that it was given, never what it is. Where that backend does not
 * take it, the card says so; it is declined from anywhere. */
export function SecretCard({
	conversation, message, closed, question, children,
}: {
	conversation: ConversationKey;
	message: TeamMessage;
	closed: boolean;
	question?: {
		ask: TeamAskState;
		response: SecretResponse;
		settled: TeamAnswerValue | "words" | undefined;
		decline: Answering;
	};
	children?: ReactNode;
}) {
	const { response, decline } = question ?? {};
	const { snapshot, actions } = useTeamChannels();
	const secrets = actions.secrets;
	// The computer the agent's backend runs on: a server's, as the person
	// calls it; this computer's has no name here.
	const { organization } = conversationOf(conversation);
	const computer = snapshot.organizations.find((each) => each.id === organization)?.server;
	const [busy, setBusy] = useState(false);
	const [notice, setNotice] = useState<TeamNotice>();
	const heard = snapshot.messages.get(conversation);
	const { held, sent, stale, nowMs, readAgain } = useHeldSecret(secrets, conversation, message.seq, heard, !question);
	const agent = snapshot.directory.get(message.author)?.name || message.author;
	const here = secrets !== undefined && message.author !== snapshot.viewer;
	if (!question && !sent) return children;
	const view = question ? secretCardView(question.ask, question.settled, held, here, nowMs, secrets?.release)
		: heldView(held, nowMs, "once") ?? { view: "gone" as const };
	const off = busy || closed || decline?.off === true;
	const change = (request: (secrets: TeamSecretActions) => Promise<TeamOutcome>) => {
		if (!secrets) return;
		setBusy(true);
		void settle(() => request(secrets)).then((outcome) => {
			setBusy(false);
			setNotice(outcome.notice);
			readAgain();
		});
	};
	const note = view.view in SECRET_NOTE ? SECRET_NOTE[view.view as keyof typeof SECRET_NOTE] : undefined;
	return (
		<div className="flex max-w-md flex-col gap-1.5">
			{sent && <>
				{message.editedAtMs !== undefined && children}
				<SecretSource phone={sent.phoneName} label={sent.label} />
				{sent.command && <WithCode words="team.secret.askedBy" slot="command" code={sent.command} />}
			</>}
			{response && <>
				{view.view === "held" && held && held !== "none" && <SecretSource phone={held.phoneName} />}
				<WithCode words="team.secret.as" slot="name" code={response.name} />
				<InsetPanel className="px-2 py-1">
					<code className="font-mono break-all whitespace-pre-wrap">{response.command}</code>
				</InsetPanel>
				<WithCode words="team.secret.in" slot="folder" code={response.folder} />
			</>}
			{view.view === "give" && response && decline && (
				<AnswerSecret agent={agent} check={secrets?.check} conversation={conversation} seq={message.seq} heard={heard} decline={decline}>
					{(ready, deadline) => <SecretForm
						ready={ready}
						label={response.label}
						off={off}
						give={(value) => change((secrets) => deadline === undefined
							? secrets.give(conversation, message.seq, value)
							: secrets.give(conversation, message.seq, value, deadline))}
						cancel={() => decline.send({ kind: "secret", given: false })}
						cancelText={t("team.secret.decline")}
					/>}
				</AnswerSecret>
			)}
			{view.view === "held" && (
				<div className="flex flex-wrap items-center gap-x-2 gap-y-1">
					<p className="m-0 text-muted-foreground">{stale ? t("team.secret.statusUnknown") : t(sent ? "team.secret.waitingOnce" : "team.secret.held", { time: held && held !== "none" && held.timed ? untilTime(view.untilMs) : clockTime(view.untilMs) })}</p>
					<Button
						type="button"
						size="xs"
						wrap
						variant="outline"
						className="text-[length:inherit] leading-[inherit] font-normal"
						disabled={busy || closed}
						onClick={() => change((secrets) => secrets.takeBack(conversation, message.seq))}
					>
						{t("team.secret.takeBack")}
					</Button>
				</div>
			)}
			{view.view === "stopped" && response && (
				<p className="m-0 text-muted-foreground" ref={whenShown(() => secrets?.told?.(conversation, message.seq))}>
					{t("team.secret.stopped", { agent, label: response.label })}
				</p>
			)}
			{note && (
				<p className="m-0 text-muted-foreground">
					{view.view === "released" && view.atMs !== undefined ? <ReleasedAt atMs={view.atMs} nowMs={nowMs} /> : t(note)}
				</p>
			)}
			{/* Why it can't be given here comes first, then what can be done. */}
			{view.view === "elsewhere" && <GiveItOn computer={computer} />}
			{view.view === "elsewhere" && decline?.allowed && (
				<Button
					type="button"
					size="xs"
					wrap
					variant="outline"
					className="self-start text-[length:inherit] leading-[inherit] font-normal"
					disabled={off}
					onClick={() => decline.send({ kind: "secret", given: false })}
				>
					{t("team.secret.decline")}
				</Button>
			)}
			{/* A change not taken, while the card still stands where it was:
			    one that moved on since says so itself. */}
			{notice && (view.view === "give" || view.view === "held") && <TeamInlineNotice notice={notice} />}
		</div>
	);
}

/** The line under a server agent's question that asks leave: the leave is
 * for that server, named as the person calls it, its words kept whole. */
function AsksOn({ server }: { server: string }) {
	const [before = "", ...after] = t("team.question.permissionOn", { server: "\u0000" }).split("\u0000");
	return (
		<p className="m-0 text-muted-foreground">
			{before}
			<WholeWords text={server} />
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
 * A server agent's question that asks leave says which server it is for,
 * also one asked in words alone. */
export function TeamAsk({ conversation, message }: { conversation: ConversationKey; message: TeamMessage }) {
	const { snapshot, actions } = useTeamChannels();
	const [busy, setBusy] = useState(false);
	// An answer the host took, or keeps to send again, is the answer: a
	// second one would only be refused as settled.
	const [sent, setSent] = useState(false);
	const [notice, setNotice] = useState<TeamNotice>();
	const closed = usePlaceNotice(conversation) === "closed";
	const ask = message.ask;
	const { organization } = conversationOf(conversation);
	const server = ask?.permission ? snapshot.organizations.find((each) => each.id === organization)?.server : undefined;
	if (!ask?.response) {
		return server === undefined ? null : (
			<div data-slot="team-ask" className="flex flex-col gap-1.5 pt-0.5">
				<AsksOn server={server} />
			</div>
		);
	}
	const { response } = ask;
	const settled = settledAnswer(ask, message.seq, snapshot.messages.get(conversation));
	const note = askNoteKey(ask, settled);
	const later = askOtherwise(ask);
	const answering: Answering = {
		allowed: askTakesAnswer(ask) && message.author !== snapshot.viewer,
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
	return (
		<div data-slot="team-ask" className="flex flex-col gap-1.5 pt-0.5">
			{response.kind === "select" && <Choices response={response} settled={value} answering={answering} />}
			{response.kind === "fields" && <Fields fields={response.fields} settled={value} answering={answering} />}
			{response.kind === "secret" && (
				<SecretCard
					conversation={conversation}
					message={message}
					question={{ ask, response, settled, decline: answering }}
					closed={closed}
				/>
			)}
			{server !== undefined && <AsksOn server={server} />}
			{note && <p className="m-0 text-muted-foreground">{t(note)}</p>}
			{later && (
				<p className="m-0 max-w-[var(--prose-message-max-width,75ch)] text-muted-foreground">
					{later.key === "team.question.otherwise"
						? t(later.key, { time: momentLabel(later.byMs, Date.now()), otherwise: later.otherwise })
						: t(later.key, { otherwise: later.otherwise })}
				</p>
			)}
			{notice && <TeamInlineNotice notice={notice} />}
			{project && <TeamKeepDecided conversation={conversation} seq={message.seq} project={project} />}
		</div>
	);
}
