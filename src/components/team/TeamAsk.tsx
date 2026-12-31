import { Check } from "lucide-react";
import { type ReactNode, useEffect, useId, useReducer, useState } from "react";
import { useNowTick } from "@/components/spaces/useNowTick";
import { SecretLifetime, SecretTime } from "@/components/team/SecretLifetime";
import { KeptAsker, keptFailed, useKeptChoices } from "@/components/team/KeptValues";
import { SecretForm } from "@/components/team/SecretForm";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { ChoiceButton, ChoiceGroup } from "@/components/team/TeamChoices";
import { TeamKeepDecided } from "@/components/team/TeamDecisions";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { usePlaceNotice } from "@/components/team/useChannelsSelection";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { InsetPanel } from "@/components/ui/inset-panel";
import { Label } from "@/components/ui/label";
import { WholeWords } from "@/components/ui/whole-words";
import { t, tAround } from "@/lib/i18n";
import { answerFitsResponse } from "@/lib/interactions/interactionProjection";
import {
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
	dmPartner,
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
import { useServerOnce } from "@/lib/team/direct/useServerOnce";
import { whenShown } from "@/lib/team/direct/secretEnds";
import { clockTime, momentLabel } from "@/lib/ui/moment";
import { useUnsentText } from "@/lib/ui/unsentText";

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
			<ChoiceGroup label={t("team.question.options")} offered={[allowed, response.options.map(({ id }) => id)]}>
				{response.options.map((option) => {
					const on = chosen.has(option.id);
					return (
						<ChoiceButton
							key={option.id}
							pressed={on}
							disabled={!allowed || off}
							title={option.descriptionMarkdown}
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
						</ChoiceButton>
					);
				})}
			</ChoiceGroup>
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
	useUnsentText(allowed && !settled && Object.values(typed).some((answer) => answer.trim() !== ""));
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

/** Keep the person's server name whole in both kinds of request. */
function ServerLine({ server, words }: { server: string; words: string }) {
	const [before, after] = tAround(words, "server");
	return (
		<p className="m-0 text-muted-foreground">
			{before}
			<WholeWords text={server} />
			{after}
		</p>
	);
}

function GiveItOn({ computer }: { computer: string | undefined }) {
	const { actions: { watchAnsweringPhone } } = useTeamChannels();
	const [confirmed, setConfirmed] = useState<typeof watchAnsweringPhone>();
	useEffect(() => {
		if (computer === undefined) return;
		return watchAnsweringPhone?.((allowed) => setConfirmed(() => allowed ? watchAnsweringPhone : undefined));
	}, [computer, watchAnsweringPhone]);
	if (computer === undefined) return <p className="m-0 text-muted-foreground">{t("team.secret.elsewhereUnnamed")}</p>;
	return <>
		<ServerLine server={computer} words="team.secret.server" />
		{confirmed && confirmed === watchAnsweringPhone && <ServerLine server={computer} words="team.secret.serverPhone" />}
	</>;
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
	offered?: TeamSecretActions["sent"],
) {
	const [sent, setSent] = useState<SentSecret>();
	// Uses add no message to the conversation. Refresh a waiting offer
	// on the shared clock so the open card follows its history too.
	const waiting = !!sent?.history && sent.held !== "none" && sent.held.state === "held";
	const tick = useNowTick(waiting);
	const refresh = waiting ? tick : undefined;
	const [stale, setStale] = useState(false);
	const [held, setHeld] = useState<TeamHeldSecret | "none">();
	const [nowMs, setNowMs] = useState(() => Date.now());
	const [reads, readAgain] = useReducer((count: number) => count + 1, 0);
	useEffect(() => {
		if (!secrets && !offered) return;
		let current = true;
		const read = async () => {
			if (offered) {
				const offer = await offered(conversation, seq);
				if (!current) return;
				setStale(!offer);
				if (!offer) return;
				setSent(offer);
				setHeld(offer.held);
			} else {
				const cards = await secrets?.held(conversation, seq);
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
	}, [secrets, conversation, seq, heard, reads, offered, refresh]);
	const offset = sent?.offset ?? 0;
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
			Math.max(0, untilMs - Date.now() - offset) + (stale ? 2_000 : 1_000),
		);
		return () => window.clearTimeout(timer);
	}, [untilMs, stale, offset]);
	return { held, sent, stale, nowMs: nowMs + offset, readAgain };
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
	const [tries, retry] = useReducer((n: number) => n + 1, 0);
	useEffect(() => {
		if (!check) return;
		let current = true;
		void settle(() => check(conversation, seq)).then((result) => { if (current) setRoom(result.taken ? { ...result, received: Date.now() } : result); });
		return () => { current = false; };
	}, [check, conversation, seq, heard, tries]);
	if (!check || room?.taken) {
		if (!room?.taken || room.nowMs === undefined) return children(true);
		return <SecretLifetime clock={{ nowMs: room.nowMs, received: room.received }} agent={agent} scope="answer">
			{children}
		</SecretLifetime>;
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
 * held. The value goes to the backend that runs the agent, which tells the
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
	const [localKept, readKept] = useKeptChoices(question?.ask.state === "open" ? secrets : undefined, conversation, { seq: message.seq });
	const { held: localHeld, sent, stale, nowMs, readAgain } = useHeldSecret(secrets, conversation, message.seq, heard, question ? undefined : actions.serverOnce?.offers?.sent ?? secrets?.sent);
	const direct = sent?.history && snapshot.conversations.get(organization)?.find((entry) => entry.key === conversation);
	const agent = question ? snapshot.directory.get(message.author)?.name || message.author
		: (direct && dmPartner(snapshot, direct.conversation)?.name) || t("team.agent.yours");
	const author = snapshot.directory.get(message.author);
	const remote = useServerOnce(computer && question && message.author !== snapshot.viewer ? actions.serverOnce : undefined,
		message, author?.kind === "agent" ? author.agentId : undefined, heard);
	const kept = computer ? remote.preview?.server?.kept : localKept;
	const held = remote.preview ? (remote.preview.held ?? "none") : localHeld;
	const here = (computer === undefined ? secrets !== undefined : remote.preview?.ready === true) && message.author !== snapshot.viewer;
	if (!question && !sent) return children;
	const view = remote.uncertainUntil !== undefined
		? remote.nowMs < remote.uncertainUntil ? { view: "uncertain" as const, untilMs: remote.uncertainUntil } : { view: "gone" as const }
		: question ? secretCardView(question.ask, question.settled, held, here, remote.preview ? remote.nowMs : nowMs, remote.preview ? "once" : secrets?.release)
		: heldView(held, nowMs, "once") ?? { view: "gone" as const };
	const off = busy || !!remote.busy || closed || decline?.off === true;
	const change = async (request: () => Promise<TeamOutcome>) => {
		setBusy(true);
		const outcome = await settle(request);
		setBusy(false);
		// The form says what is wrong with a kept value.
		const failed = keptFailed(outcome);
		setNotice(failed ? undefined : outcome.notice);
		if (failed) readKept();
		readAgain();
		return outcome;
	};
	const label = response?.label ?? sent?.label;
	const note = view.view in SECRET_NOTE ? SECRET_NOTE[view.view as keyof typeof SECRET_NOTE] : undefined;
	return (
		<div className="flex max-w-md flex-col gap-1.5">
			{sent && <>
				{message.editedAtMs !== undefined && children}
				<SecretSource phone={sent.phoneName} label={sent.label} />
				{sent.command && <WithCode words="team.secret.askedBy" slot="command" code={sent.command} />}
			</>}
			{response && <>
				{computer && remote.preview && <p className="m-0"><WholeWords text={agent} /></p>}
				{view.view === "held" && !computer && held && held !== "none" && <SecretSource phone={held.phoneName} />}
				{view.view === "give" && !computer && <KeptAsker agent={agent} choices={kept} />}
				<WithCode words={computer && remote.preview ? "team.secret.serverAs" : "team.secret.as"} slot="name" code={response.name}
					vars={computer ? { server: computer } : undefined} />
				<InsetPanel className="px-2 py-1">
					<code className="font-mono break-all whitespace-pre-wrap">{response.command}</code>
				</InsetPanel>
				{view.view === "give" && (kept || remote.preview) && <p className="m-0 text-meta text-muted-foreground">{t("team.secret.canCopy")}</p>}
				<WithCode words="team.secret.in" slot="folder" code={response.folder} />
			</>}
			{view.view === "give" && response && decline && (
				<AnswerSecret agent={agent} check={secrets?.check} conversation={conversation} seq={message.seq} heard={heard} decline={decline}>
					{(ready, deadline) => <SecretForm
						key={remote.preview?.binding}
						ready={ready}
						label={response.label}
						off={off}
						kept={kept}
						server={computer && remote.preview?.server ? { name: computer, login: remote.preview.server.user } : undefined}
						keepAs={response.label}
						give={(secret) => remote.preview ? remote.give(secret) : secrets && change(() => deadline === undefined
							? secrets.give(conversation, message.seq, secret)
							: secrets.give(conversation, message.seq, secret, deadline))}
						cancel={() => decline.send({ kind: "secret", given: false })}
						cancelText={t("team.secret.decline")}
					/>}
				</AnswerSecret>
			)}
			{(view.view === "held" || view.view === "uncertain") && (
				<div className="flex flex-wrap items-center gap-x-2 gap-y-1">
					<p className="m-0 text-muted-foreground">{stale && !computer ? t("team.secret.statusUnknown") : <SecretTime
						words={stale && computer ? "team.secret.serverPending" : remote.problem === "serverTakeBack" ? "team.secret.serverTakeBack" : view.view === "uncertain" ? "team.secret.serverMayUse" : sent?.history ? "team.secret.waitingUntil" : sent ? "team.secret.waitingOnce" : "team.secret.held"}
						server={computer}
						atMs={view.untilMs}
						text={remote.preview || (held && held !== "none" && held.timed) ? undefined : clockTime(view.untilMs)}
					/>}</p>
					{view.view === "uncertain" && (
						<Button type="button" size="xs" wrap variant="outline"
							className="text-[length:inherit] leading-[inherit] font-normal" disabled={remote.busy}
							onClick={() => void remote.retry()}>{t("common.recheck")}</Button>
					)}
					<Button
						type="button"
						size="xs"
						wrap
						variant="outline"
						className="text-[length:inherit] leading-[inherit] font-normal"
						disabled={busy || !!remote.busy || (closed && !remote.preview)}
						onClick={() => remote.preview ? void remote.takeBack() : sent?.takeBack ? void change(sent.takeBack)
							: secrets && void change(() => secrets.takeBack(conversation, message.seq))}
					>
						{t("team.secret.takeBack")}
					</Button>
				</div>
			)}
			{view.view === "stopped" && label !== undefined && (
				<p className="m-0 text-muted-foreground" ref={whenShown(() => secrets?.told?.(conversation, message.seq))}>
					{t("team.secret.stopped", { agent, label })}
				</p>
			)}
			{note && (
				<p className="m-0 text-muted-foreground">
					{view.view === "released" && view.atMs !== undefined ? <SecretTime words="team.secret.releasedAt" atMs={view.atMs} text={momentLabel(view.atMs, nowMs)} /> : t(note)}
				</p>
			)}
			{sent?.history && sent.history.uses.length > 0 && (
				<ol className="m-0 flex max-h-56 flex-col gap-2 overflow-y-auto p-0">
					{sent.history.uses.map(({ atMs, command }, index) => (
						<li key={index}>
							<SecretTime atMs={atMs} />
							<WithCode words="team.secret.askedBy" slot="command" code={command} />
						</li>
					))}
				</ol>
			)}
			{sent?.history && sent.history.earlier > 0 && (
				<p className="m-0 text-muted-foreground">{sent.history.earlier === 1
					? t("team.secret.earlierUses.one") : t("team.secret.earlierUses", { count: sent.history.earlier })}</p>
			)}
			{/* Why it can't be given here comes first, then what can be done. */}
			{view.view === "elsewhere" && (remote.pending ? t("common.loading") : <GiveItOn computer={computer} />)}
			{computer && remote.uncertainUntil === undefined && remote.problem && remote.problem !== "serverTakeBack" && (
				<p role="status" className="m-0 break-words text-muted-foreground">{t(`team.secret.${remote.problem}`, { server: computer })}</p>
			)}
			{remote.canRefresh && <Button type="button" size="xs" variant="outline" className="self-start"
				onClick={() => void remote.retry()}>{t("common.refresh")}</Button>}
			{!remote.preview && remote.problem && remote.problem !== "serverUpdate" && (
				<Button type="button" size="xs" variant="outline" className="self-start" disabled={remote.busy}
					onClick={() => void remote.retry()}>{t("common.recheck")}</Button>
			)}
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
			{remote.preview?.notice && <TeamInlineNotice notice={remote.preview.notice} />}
			{notice && (view.view === "give" || view.view === "held") && <TeamInlineNotice notice={notice} />}
		</div>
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
				<ServerLine server={server} words="team.question.permissionOn" />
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
			{server !== undefined && <ServerLine server={server} words="team.question.permissionOn" />}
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
