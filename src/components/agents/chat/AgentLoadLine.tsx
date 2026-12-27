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
	useContext,
	useEffect,
	useLayoutEffect,
	useRef,
	useState,
} from "react";
import { WaitBar } from "@/components/team/WaitBar";
import { Button, ConfirmationButton } from "@/components/ui/button";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogFooter,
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
import { t, tAround } from "@/lib/i18n";
import { CHAT_QUIET_ACTION } from "@/lib/ui/chatQuietAction";
import {
	type AgentLoadV1,
	type Handover,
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
					(fact.line || fact.messageCount) && fact.untilMs > 0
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

export function AgentLoadLine({
	agentId,
	profile,
	provider,
	busy,
	ended,
	send,
	disabled,
	indented,
}: Target & {
	provider?: string;
	busy: boolean;
	ended?: boolean;
	send?: (command: string) => Promise<unknown>;
	disabled?: boolean;
	indented?: boolean;
}) {
	const beside = useContext(AgentLoadInMainConversation);
	const command = shortCompactCommand(provider);
	const { fact, hide } = useAgentLoad({
		agentId,
		profile: beside ? undefined : profile,
	});
	const [asking, setAsking] = useState<{ episode: string; fresh: boolean }>();
	const [started, setStarted] = useState<{
		fact: AgentLoadV1;
		status: Handover;
	}>();
	const [waiting, setWaiting] = useState<string>();
	const [sending, setSending] = useState(false);
	const [failed, setFailed] = useState(false);
	const [resendFailed, setResendFailed] = useState<string>();
	const hadHandover = useRef(false);
	const returnedAt = useRef(-Infinity);
	useEffect(() => {
		if (!busy) setWaiting(undefined);
	}, [busy]);
	const status =
		started && started.fact === fact ? started.status : fact?.handover;
	useLayoutEffect(() => {
		if (status) setAsking(undefined);
		else if (hadHandover.current) returnedAt.current = performance.now();
		hadHandover.current = !!status;
	}, [status]);
	if (status) {
		const key = status.episode ?? fact?.episode;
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
				</span>
				{status.state === "uncertain" && (
					<Button
						variant="outline"
						size="xs"
						wrap
						className={CHAT_QUIET_ACTION}
						disabled={sending}
						onClick={() => void resend()}
					>
						{t("agents.handover.resend")}
					</Button>
				)}
				{status.state !== "writing" && status.state !== "starting" && (
					<IconButton
						disabled={sending}
						title={
							status.state === "waiting"
								? t("agents.handover.withdraw")
								: t("agents.compaction.hide")
						}
						onClick={() => {
							if (started?.fact === fact && status.state === "failed")
								setStarted(undefined);
							else if (key) hide.current(key);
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
	const sources = loadSenders(fact);
	const { episode } = fact;
	const confirm = async () => {
		if (!command || !send || sending || disabled) return;
		setFailed(false);
		setAsking(undefined);
		setSending(true);
		if (busy && !fresh) setWaiting(episode);
		try {
			if (fresh && offer) {
				const status = await reduceAgentContext(agentId);
				if (status.state !== "queued") setStarted({ fact, status });
			} else if (!fresh) await send(command);
		} catch (error) {
			if (fresh)
				setStarted({
					fact,
					status: {
						state: "failed",
						reason: dureBackendRefused(error, "agent_context_busy")
							? "busy"
							: "unconfirmed",
					},
				});
			else setFailed(true);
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
					// A replacement button can restart the browser's click count.
					if (event.detail < 2 && performance.now() - returnedAt.current >= 500)
						hide.current();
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
					<DialogFooter className="flex-row flex-wrap justify-end">
						<ConfirmationButton
							onClick={() => void confirm()}
							disabled={disabled || sending}
						>
							{fresh
								? t("agents.handover.confirm")
								: t("agents.compaction.confirm")}
						</ConfirmationButton>
						<ConfirmationButton
							variant="glass"
							onClick={() => setAsking(undefined)}
						>
							{fresh
								? t("agents.handover.cancel")
								: t("agents.compaction.cancel")}
						</ConfirmationButton>
					</DialogFooter>
				</DialogContent>
			</Dialog>
		</WaitBar>
	);
}
