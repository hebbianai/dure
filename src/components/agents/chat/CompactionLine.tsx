import { hostTurnRuns } from "@/lib/agents/agentStateModel";
import { hostPromptTakesMessage } from "@/lib/agents/hostPromptAdmission";
import { compactNative } from "@/lib/agents/chat/compactNative";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import type { Agent } from "@/types";
import { X } from "lucide-react";
import { createContext, useContext, useEffect, useRef, useState } from "react";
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
	onCompactionChange,
	shortCompactCommand,
} from "@/lib/agents/compaction";
import { t, tAround } from "@/lib/i18n";
import { CHAT_QUIET_ACTION } from "@/lib/ui/chatQuietAction";
import { type CompactionV1, readCompaction } from "@/lib/ipc/dureCompaction";

// The Work side can open the very same chat beside a direct conversation.
export const CompactionInMainConversation = createContext(false);

type Target = { agentId: string; profile: string | undefined };

export function useCompaction({ agentId, profile }: Target) {
	const [reading, setReading] = useState<{
		agentId: string;
		profile: string;
		fact?: CompactionV1;
	}>();
	const hide = useRef<() => void>(() => {});
	useEffect(() => {
		if (!profile) return;
		let revision = 0;
		let timer: ReturnType<typeof setTimeout>;
		const read = async (episode?: string) => {
			const request = ++revision;
			const fact = await readCompaction(profile, agentId, episode).catch(
				() => undefined,
			);
			if (request !== revision) return;
			setReading({ profile, agentId, fact });
			clearTimeout(timer);
			// Only wake at midnight or a window boundary, never tick the figure.
			if (fact) {
				const midnight = new Date().setHours(24, 0, 0, 0);
				const at =
					(fact.showLine || fact.line || fact.messageCount) && fact.untilMs > 0
						? Math.min(midnight, fact.untilMs)
						: midnight;
				timer = setTimeout(() => void read(), Math.max(1000, at - Date.now()));
			}
			hide.current = () => {
				if (fact?.episode) void read(fact.episode);
			};
		};
		void read();
		const stop = onCompactionChange((backend, ids) => {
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

function CompactionSenders({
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

export function NativeCompaction({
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
	if (runtime.lifecycle !== "running") return null;
	return (
		<CompactionLine
			key={JSON.stringify([runtime.terminalEpoch, agent.conversationId])}
			indented={indented}
			agentId={agent.id}
			profile={profile}
			provider={agent.provider}
			busy={hostTurnRuns(runtime)}
			disabled={
				disabled ||
				!hostPromptTakesMessage(runtime.attention, runtime.programStatus?.state)
			}
			send={(text) => compactNative(agent, profile, runtime, text)}
		/>
	);
}

export function CompactionLine({
	agentId,
	profile,
	provider,
	busy,
	send,
	disabled,
	indented,
}: Target & {
	provider?: string;
	busy: boolean;
	send?: (command: string) => Promise<unknown>;
	disabled?: boolean;
	indented?: boolean;
}) {
	const beside = useContext(CompactionInMainConversation);
	const command = shortCompactCommand(provider);
	const { fact, hide } = useCompaction({
		agentId,
		profile: beside ? undefined : profile,
	});
	const [asking, setAsking] = useState<string>();
	const [waiting, setWaiting] = useState<string>();
	const [sending, setSending] = useState(false);
	const [failed, setFailed] = useState(false);
	useEffect(() => {
		if (!busy) setWaiting(undefined);
	}, [busy]);
	if (!fact?.showLine && !fact?.line) return null;
	const load = fact.line === "often" || fact.line === "messages";
	const sources = loadSenders(fact);
	const { episode } = fact;
	const confirm = async () => {
		if (!command || !send || sending || disabled) return;
		setFailed(false);
		setAsking(undefined);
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
		<WaitBar tone="quiet" slot="compaction-line" indented={indented}>
			<div className="flex min-w-0 flex-1 flex-col items-start self-center [overflow-wrap:anywhere]">
				<Titled
					size="sm"
					title={
						sources && (
							<span className="block max-w-[calc(100vw-2.5rem)] text-pretty">
								<CompactionSenders parts={sources} />
							</span>
						)
					}
				>
					<span
						tabIndex={sources ? 0 : undefined}
						className="rounded-sm text-pretty focus-visible:ring-2 focus-visible:ring-ring [&:lang(zh)]:text-balance"
					>
						{load ? (
							loadSentence(fact)
						) : waiting === episode && busy ? (
							t("agents.compaction.waiting")
						) : (
							<CompactionTime seconds={fact.figureSeconds} />
						)}
					</span>
				</Titled>
				{!load && failed && t("agents.nativeChat.error.unconfirmed")}
				{!load && command && send && waiting !== episode && (
					<Button
						type="button"
						variant="outline"
						size="xs"
						wrap
						// Align the label, leaving 3px in the transcript gutter for the focus ring.
						className={`${CHAT_QUIET_ACTION} mt-1 -ml-1.75 px-1.5`}
						disabled={disabled || sending}
						onClick={() => setAsking(episode)}
					>
						{t("agents.compaction.action")}
					</Button>
				)}
			</div>
			<IconButton
				title={t("agents.compaction.hide")}
				onClick={() => hide.current()}
			>
				<X />
			</IconButton>
			<Dialog
				open={!load && asking === episode}
				onOpenChange={(open) => {
					if (!open) setAsking(undefined);
				}}
			>
				<DialogContent showCloseButton={false}>
					<DialogHeader>
						<DialogTitle>{t("agents.compaction.title")}</DialogTitle>
						<DialogDescription>{t("agents.compaction.body")}</DialogDescription>
					</DialogHeader>
					<DialogFooter className="flex-row justify-end">
						<ConfirmationButton
							onClick={() => void confirm()}
							disabled={disabled || sending}
						>
							{t("agents.compaction.confirm")}
						</ConfirmationButton>
						<ConfirmationButton
							variant="glass"
							onClick={() => setAsking(undefined)}
						>
							{t("agents.compaction.cancel")}
						</ConfirmationButton>
					</DialogFooter>
				</DialogContent>
			</Dialog>
		</WaitBar>
	);
}
