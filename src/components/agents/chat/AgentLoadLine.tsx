import { agentKey } from "@/lib/work/conversationList";
import { openWorkRow } from "@/lib/work/openWorkRow";
import { dureBackendRefused } from "@/lib/ipc/dureBackend";
import { reduceAgentContext } from "@/lib/ipc/dureAgentContext";
import { hostTurnRuns } from "@/lib/agents/agentStateModel";
import { hostPromptTakesMessage } from "@/lib/agents/hostPromptAdmission";
import { compactNative } from "@/lib/agents/chat/compactNative";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import type { Agent } from "@/types";
import { X } from "lucide-react";
import {
	createContext,
	type MouseEventHandler,
	useContext,
	useEffect,
	useLayoutEffect,
	useRef,
	useState,
} from "react";
import { WorkDigest } from "@/components/work/WorkDigest";
import { WaitBar } from "@/components/team/WaitBar";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import { Button } from "@/components/ui/button";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { Titled } from "@/components/ui/tooltip";
import { IconButton } from "@/components/ui/icon-button";
import {
	compactionDuration,
	loadSentence,
	loadSenders,
	onAgentLoadChange,
	shortCompactCommand,
	refreshAgentLoad,
} from "@/lib/agents/agentLoad";
import { messageLang, t, tAround } from "@/lib/i18n";
import { CHAT_QUIET_ACTION } from "@/lib/ui/chatQuietAction";
import {
	type AgentLoadV1,
	type Handover,
	type KeptMessages,
	readAgentLoad,
} from "@/lib/ipc/dureAgentLoad";

// The Work side can open the very same chat beside a direct conversation.
export const AgentLoadInMainConversation = createContext(false);

type Target = { agentId: string; profile: string | undefined };

export function useAgentLoad({ agentId, profile }: Target) {
	const [reading, setReading] = useState<{
		agentId: string;
		profile: string;
		fact?: AgentLoadV1;
	}>();
	const hide = useRef<(key?: string) => void>(() => {});
	useEffect(() => {
		if (!profile) return;
		let revision = 0;
		let timer: ReturnType<typeof setTimeout>;
		const read = async (episode?: string) => {
			const request = ++revision;
			const fact = await readAgentLoad(profile, agentId, episode).catch(
				() => undefined,
			);
			if (request !== revision) return;
			setReading({ profile, agentId, fact });
			clearTimeout(timer);
			// Only wake at midnight or a window boundary, never tick the figure.
			if (fact) {
				const midnight = new Date().setHours(24, 0, 0, 0);
				const at =
					(fact.line || fact.messageCount || fact.handOff) && fact.untilMs > 0
						? Math.min(midnight, fact.untilMs)
						: midnight;
				timer = setTimeout(() => void read(), Math.max(1000, at - Date.now()));
			}
			hide.current = (key = fact?.episode) => {
				if (key) void read(key);
			};
		};
		void read();
		const stop = onAgentLoadChange((backend, ids) => {
			if (profile === backend && (!ids || ids.includes(agentId))) void read();
		});
		return () => {
			revision++;
			stop();
			clearTimeout(timer);
		};
	}, [agentId, profile]);
	const fact =
		reading?.agentId === agentId && reading.profile === profile
			? reading.fact
			: undefined;
	return { fact, hide };
}

function AgentLoadSenders({
	parts,
}: {
	parts: NonNullable<ReturnType<typeof loadSenders>>;
}) {
	return (
		<>
			{parts.map(({ slot, text }) =>
				slot ? (
					<span
						key={slot}
						className="inline-block max-w-full align-bottom [overflow-wrap:anywhere]"
					>
						{text}
					</span>
				) : (
					text
				),
			)}
		</>
	);
}

function CompactionTime({ seconds }: { seconds: number }) {
	const [before, after] = tAround("agents.compaction.line", "duration");
	return (
		<>
			{before}
			<span className="whitespace-nowrap">{compactionDuration(seconds)}</span>
			{after}
		</>
	);
}

export function NativeAgentLoad({
	agent,
	runtime,
	profile,
	disabled,
	indented,
}: {
	agent: Agent;
	runtime: HmuxAgentRuntimeState;
	profile: string;
	disabled?: boolean;
	indented?: boolean;
}) {
	if (runtime.lifecycle === "starting") return null;
	return (
		<AgentLoadLine
			key={JSON.stringify([runtime.terminalEpoch, agent.conversationId])}
			terminal
			indented={indented}
			agentId={agent.id}
			profile={profile}
			provider={agent.provider}
			busy={hostTurnRuns(runtime)}
			ended={runtime.lifecycle === "exited"}
			disabled={
				disabled ||
				!hostPromptTakesMessage(runtime.attention, runtime.programStatus?.state)
			}
			send={(text) => compactNative(agent, profile, runtime, text)}
		/>
	);
}

function handoverReason(reason?: string) {
	switch (reason) {
		case "too_long":
			return t("agents.handover.tooLong");
		case "empty":
			return t("agents.handover.empty");
		case "question":
			return t("agents.handover.question");
		case "interrupted":
			return t("agents.handover.interrupted");
		case "interleaved":
			return t("agents.handover.interleaved");
		case "changed":
			return t("agents.handover.changed");
		default:
			return t("agents.handover.unconfirmed");
	}
}

function LineAction(props: {
	children: string;
	disabled?: boolean;
	onClick: MouseEventHandler;
}) {
	return (
		<Button
			type="button"
			variant="outline"
			size="xs"
			wrap
			className={CHAT_QUIET_ACTION}
			{...props}
		/>
	);
}

/** The second click of a double-click can land on the button that took the
 * first one's place, which restarts the browser's click count. */
function useMeantClick(shown: string | undefined) {
	const last = useRef<string>(undefined);
	const replacedAt = useRef(-Infinity);
	useLayoutEffect(() => {
		if (last.current && last.current !== shown)
			replacedAt.current = performance.now();
		last.current = shown;
	}, [shown]);
	return (event: { detail: number }) =>
		event.detail < 2 && performance.now() - replacedAt.current >= 500;
}

function waitingMessages(waiting: number) {
	return waiting === 1
		? t("agents.kept.waitingOne")
		: t("agents.kept.waiting", { count: waiting });
}

/** A message that only the person may send again, with its text so that they
 * see which one it is (#4782). */
function UnconfirmedMessage({
	agentId,
	profile,
	message,
	indented,
	hide,
}: Target & {
	message: NonNullable<KeptMessages["unconfirmed"]>;
	indented?: boolean;
	hide: (episode: string) => void;
}) {
	const { count, episode, state, text } = message;
	const shown = `${state} ${episode}`;
	const [sending, setSending] = useState<string>();
	const [failed, setFailed] = useState<string>();
	const meant = useMeantClick(shown);
	const resend = async () => {
		setSending(shown);
		setFailed(undefined);
		try {
			await reduceAgentContext(agentId, undefined, episode);
		} catch {
			setFailed(shown);
			setSending(undefined);
		}
		// A refusal can mean that the message is for another conversation now.
		refreshAgentLoad("local", [agentId]);
	};
	return (
		<WaitBar tone="quiet" slot="agent-unconfirmed-message" indented={indented}>
			<div className="flex min-w-0 flex-1 flex-col items-start gap-1 self-center [overflow-wrap:anywhere]">
				<span role="status" className="text-pretty">
					{failed === shown
						? t("agents.kept.resendFailed")
						: state === "uncertain"
							? t("agents.kept.uncertain")
							: t("agents.kept.otherConversation")}
					{count > 1 && ` ${t("agents.kept.first", { count })}`}
					{profile !== "local" && ` ${t("agents.kept.copyToSend")}`}
				</span>
				<blockquote
					// biome-ignore lint/a11y/noNoninteractiveTabindex: a scrolling region the keyboard must reach
					tabIndex={0}
					lang={messageLang(text)}
					className="max-h-[4lh] w-full overflow-y-auto rounded-sm border-l-2 pl-2 whitespace-pre-wrap text-foreground focus-visible:ring-2 focus-visible:ring-ring"
				>
					{text}
				</blockquote>
				<div className="flex flex-wrap gap-1">
					{/* Like a handover, only this computer's backend takes the request. */}
					{profile === "local" && (
						<LineAction
							disabled={sending === shown}
							onClick={(event) => {
								if (meant(event)) void resend();
							}}
						>
							{state === "uncertain"
								? t("agents.handover.resend")
								: t("agents.chat.send")}
						</LineAction>
					)}
					<LineAction
						disabled={sending === shown}
						onClick={(event) => {
							if (meant(event)) hide(episode);
						}}
					>
						{t("agents.kept.dontSend")}
					</LineAction>
				</div>
			</div>
		</WaitBar>
	);
}

function HandOffLine({
	handOff,
	profile,
	indented,
}: {
	handOff: NonNullable<AgentLoadV1["handOff"]>;
	profile: string;
	indented?: boolean;
}) {
	const key = !handOff.workers ? "agents.compaction.handed"
		: handOff.workers === 1 ? "agents.compaction.handedOne" : "agents.compaction.handedMany";
	const [before, after] = tAround(key, "name", {
		count: handOff.workers ?? 0, work: handOff.work,
	});
	return (
		<WaitBar tone="quiet" slot="agent-hand-off" indented={indented}>
			<span className="line-clamp-3 min-w-0 [overflow-wrap:anywhere]">
				{before}
				<Button
					variant="link"
					type="button"
					className="h-auto whitespace-nowrap p-0 text-[1em] text-inherit underline underline-offset-2"
					onClick={() => void openWorkRow({ key: agentKey(profile, handOff.agentId) })}
				>
					{handOff.name}
				</Button>
				{after}
			</span>
		</WaitBar>
	);
}

type LineProps = Target & {
	terminal?: boolean;
	provider?: string;
	busy: boolean;
	ended?: boolean;
	send?: (command: string) => Promise<unknown>;
	disabled?: boolean;
	indented?: boolean;
};

export function AgentLoadLine(props: LineProps) {
	const { agentId, profile, indented } = props;
	const beside = useContext(AgentLoadInMainConversation);
	const load = useAgentLoad({
		agentId,
		profile: beside ? undefined : profile,
	});
	const { waiting, unconfirmed } = load.fact?.messages ?? {};
	return (
		<>
			{load.fact?.digest && <WorkDigest {...load.fact.digest} indented={indented} />}
			{unconfirmed && (
				<UnconfirmedMessage
					agentId={agentId}
					profile={profile}
					message={unconfirmed}
					indented={indented}
					hide={(episode) => load.hide.current(episode)}
				/>
			)}
			{/* The line of a handover counts them itself. */}
			{!!waiting && !load.fact?.handover && (
				<WaitBar tone="quiet" slot="agent-kept-messages" indented={indented}>
					<span role="status" className="text-pretty">
						{waitingMessages(waiting)}
					</span>
				</WaitBar>
			)}
			{profile && load.fact?.handOff && (
				<HandOffLine handOff={load.fact.handOff} profile={profile} indented={indented} />
			)}
			<LoadLine {...props} {...load} />
		</>
	);
}

function LoadLine({
	agentId,
	profile,
	terminal,
	provider,
	busy,
	ended,
	send,
	disabled,
	indented,
	fact,
	hide,
}: LineProps & ReturnType<typeof useAgentLoad>) {
	const command = shortCompactCommand(provider);
	const [asking, setAsking] = useState<{ episode: string; fresh: boolean }>();
	const [started, setStarted] = useState<{
		fact: AgentLoadV1;
		status: Handover;
	}>();
	const [waiting, setWaiting] = useState<string>();
	const [sending, setSending] = useState(false);
	const [failed, setFailed] = useState(false);
	const [resendFailed, setResendFailed] = useState<string>();
	useEffect(() => {
		if (!busy) setWaiting(undefined);
	}, [busy]);
	const status =
		started && started.fact === fact ? started.status : fact?.handover;
	const meant = useMeantClick(status?.state);
	useLayoutEffect(() => {
		if (status) setAsking(undefined);
	}, [status]);
	const startFresh = async () => {
		if (!fact || sending || disabled) return;
		setSending(true);
		try {
			const status = await reduceAgentContext(agentId);
			if (status.state !== "queued") setStarted({ fact, status });
		} catch (error) {
			setStarted({
				fact,
				status: {
					state: "failed",
					reason: dureBackendRefused(error, "agent_context_busy")
						? "busy"
						: "unconfirmed",
				},
			});
		} finally {
			setSending(false);
		}
	};
	if (status) {
		const key = status.episode;
		const waitingCount = fact?.handover && fact.messages?.waiting;
		const resend = async () => {
			if (!key || sending) return;
			setSending(true);
			setResendFailed(undefined);
			try {
				await reduceAgentContext(agentId, undefined, key);
				refreshAgentLoad("local", [agentId]);
			} catch {
				setResendFailed(key);
			} finally {
				setSending(false);
			}
		};
		return (
			<WaitBar tone="quiet" slot="agent-load-line" indented={indented}>
				<span
					role="status"
					className="flex-1 self-center text-pretty [overflow-wrap:anywhere]"
				>
					{status.state === "waiting"
						? t("agents.handover.waiting")
						: status.state === "writing"
							? t("agents.handover.writing")
							: status.state === "starting"
								? t("agents.handover.starting")
								: status.state === "uncertain"
									? key && resendFailed === key
										? t("agents.handover.resendFailed")
										: t("agents.handover.uncertain")
									: status.reason === "busy"
										? t("agents.handover.busy")
										: t("agents.handover.failed", {
												reason: handoverReason(status.reason),
											})}
					{waitingCount && ` ${waitingMessages(waitingCount)}`}
				</span>
				{status.state === "uncertain" && (
					<LineAction disabled={sending} onClick={() => void resend()}>
						{t("agents.handover.resend")}
					</LineAction>
				)}
				{status.state === "waiting" && (
					<LineAction
						disabled={sending}
						onClick={(event) => {
							if (key && meant(event)) hide.current(key);
						}}
					>
						{t("agents.handover.withdraw")}
					</LineAction>
				)}
				{status.state === "failed" &&
					status.reason !== "busy" &&
					!ended &&
					command &&
					profile === "local" && (
						<LineAction
							disabled={disabled || sending}
							onClick={() => void startFresh()}
						>
							{t("common.retry")}
						</LineAction>
					)}
				{(status.state === "failed" || status.state === "uncertain") && (
					<IconButton
						disabled={sending}
						title={t("agents.compaction.hide")}
						onClick={() => {
							// A refused request left nothing in the backend to hide.
							const kept = key ?? fact?.handover?.episode;
							if (kept) hide.current(kept);
							else setStarted(undefined);
						}}
					>
						<X />
					</IconButton>
				)}
			</WaitBar>
		);
	}
	if (ended || !fact?.line || !fact.episode) return null;
	const fresh = asking?.fresh;
	const offer = fact.canHandover && profile === "local" && !!command;
	const longOnly = fact.line === "long";
	const sources = loadSenders(fact, terminal);
	const { episode } = fact;
	const confirm = async () => {
		if (!command || !send || sending || disabled) return;
		setFailed(false);
		setAsking(undefined);
		if (fresh) {
			if (offer) await startFresh();
			return;
		}
		setSending(true);
		if (busy) setWaiting(episode);
		try {
			await send(command);
		} catch {
			setFailed(true);
			setWaiting(undefined);
		} finally {
			setSending(false);
		}
	};
	return (
		<WaitBar tone="quiet" slot="agent-load-line" indented={indented}>
			<div className="flex min-w-0 flex-1 flex-col items-start self-center [overflow-wrap:anywhere]">
				<Titled
					size="sm"
					title={
						sources && (
							<span className="block max-w-[calc(100vw-2.5rem)] text-pretty">
								<AgentLoadSenders parts={sources} />
							</span>
						)
					}
				>
					<span
						tabIndex={sources ? 0 : undefined}
						className="rounded-sm text-pretty focus-visible:ring-2 focus-visible:ring-ring [&:lang(zh)]:text-balance"
					>
						{!longOnly ? (
							loadSentence(fact)
						) : waiting === episode && busy ? (
							t("agents.compaction.waiting")
						) : (
							<CompactionTime seconds={fact.heldUpSeconds} />
						)}
					</span>
				</Titled>
				{longOnly && failed && t("agents.nativeChat.error.unconfirmed")}
				{longOnly && command && send && waiting !== episode && (
					<div className="mt-1 -ml-1.75 flex max-w-full flex-wrap gap-1">
						{(offer ? [true, false] : [false]).map((handover) => (
							<Button
								key={String(handover)}
								type="button"
								variant="outline"
								size="xs"
								wrap
								// Align the label, leaving 3px in the transcript gutter for the focus ring.
								className={`${CHAT_QUIET_ACTION} px-1.5`}
								disabled={disabled || sending}
								onClick={() => setAsking({ episode, fresh: handover })}
							>
								{handover
									? t("agents.handover.action")
									: t("agents.compaction.action")}
							</Button>
						))}
					</div>
				)}
			</div>
			<IconButton
				title={t("agents.compaction.hide")}
				onClick={(event) => {
					if (meant(event)) hide.current();
				}}
			>
				<X />
			</IconButton>
			<Dialog
				open={longOnly && asking?.episode === episode}
				onOpenChange={(open) => {
					if (!open) setAsking(undefined);
				}}
			>
				<DialogContent showCloseButton={false}>
					<DialogHeader>
						<DialogTitle>
							{fresh
								? t("agents.handover.title")
								: t("agents.compaction.title")}
						</DialogTitle>
						<DialogDescription>
							{fresh ? t("agents.handover.body") : t("agents.compaction.body")}
						</DialogDescription>
					</DialogHeader>
					<DialogActionFooter
						cancelLabel={
							fresh
								? t("agents.handover.cancel")
								: t("agents.compaction.cancel")
						}
						onCancel={() => setAsking(undefined)}
						confirmLabel={
							fresh
								? t("agents.handover.confirm")
								: t("agents.compaction.confirm")
						}
						disabled={disabled || sending}
						onConfirm={() => void confirm()}
					/>
				</DialogContent>
			</Dialog>
		</WaitBar>
	);
}
