import { Cloud, Copy } from "lucide-react";
import { createContext, useContext } from "react";
import {
	ChatTurnFailureActions,
	recoveryMoveText,
	TurnFailureDetailLine,
	UnconfirmedTurnAdvice,
	useBoxedTurnFailure,
	useChatRecoveryMove,
	useLatestTurnFailure,
	useSendUnconfirmedAgain,
	useTurnRepairs,
} from "@/components/agents/chat/ChatTurnFailureActions";
import { FailedTurnBox } from "@/components/agents/chat/FailedTurnBox";
import { FaultWait } from "@/components/team/AgentContinuesLine";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import type { AgentChatTurnBlock } from "@/lib/agents/chat/agentChatProjection";
import { formatWorkedDuration } from "@/lib/agents/chat/chatFormat";
import type { CloudStepCheck } from "@/components/agents/chat/useCloudStepCheck";
import { useCloudStep } from "@/lib/agents/chat/cloudStep";
import { useCloudStepWait } from "@/lib/agents/chat/cloudStepWait";
import { t } from "@/lib/i18n";
import { copyTextToClipboard } from "@/lib/platform/clipboardWrite";
import { CHAT_QUIET_ACTION } from "@/lib/ui/chatQuietAction";

/** Whose missing cloud step the conversation asks for (`useCloudStepOwner`). None
 * on a surface that can't ask, or once the cloud has the task: a later failure
 * isn't about its start. */
export const ChatCloudStepOwner = createContext<string | null>(null);

/** What Dure does about that step once the person went to do it. */
export const ChatCloudStepCheck = createContext<CloudStepCheck | undefined>(undefined);

// A completed turn is the norm and stays quiet: the footer shows a real
// worked-for duration when the turn ran a minute or longer, and a failed or
// canceled outcome; success is never announced. A failure leads with Dure's
// sentence and keeps the provider's own words muted on a line of their own
// beneath it. The copy action appears on
// hover or keyboard focus, after any words, so the words stay aligned with
// the turn's text. With nothing else to show, the footer takes no row: it
// overlays the turn separation below the turn's last row, so revealing the
// action never moves the transcript.
export function TurnFooter({
	turn,
	actionable,
}: {
	turn: AgentChatTurnBlock;
	/** Whether this turn's failure is the store's latest, which alone offers
	 * what to do next. */
	actionable: boolean;
}) {
	const failed = turn.state === "failed" ? turn.failure : undefined;
	const move = useChatRecoveryMove(failed?.itemId);
	const latest = useLatestTurnFailure(failed);
	const failure = actionable ? latest : failed;
	const repairing = useTurnRepairs();
	const repairs = actionable ? repairing : undefined;
	// A message nobody confirmed can be sent again also once the provider began
	// a turn of its own: nothing else of this turn's is then the next step.
	const again =
		useSendUnconfirmedAgain(turn.clientMessageId) !== undefined &&
		failed?.recoveries.includes("send_again") === true;
	const boxed = useBoxedTurnFailure(
		!repairs && (actionable || again) ? latest : undefined,
		actionable,
	);
	const step = useCloudStep(
		useContext(ChatCloudStepOwner),
		actionable ? failure?.asks : undefined,
	);
	const check = useContext(ChatCloudStepCheck);
	const sentAgain = useCloudStepWait(failed?.itemId)?.sent && !(actionable && check?.canSend);
	if (turn.state === "active") return null;
	// The row after a turn Dure lost contact with says all there is to say,
	// and so does the box.
	const outcome =
		boxed || repairs?.fault || turn.state === "completed" || turn.state === "contact_lost"
			? null
			: turn.state;
	const worked =
		turn.workedMs !== null && turn.workedMs >= 60_000
			? formatWorkedDuration(turn.workedMs)
			: null;
	const facts = outcome !== null || worked !== null;
	if (!boxed && !repairs?.fault && !facts && !turn.assistantMarkdown) return null;
	if (sentAgain) {
		return (
			<div
				data-agent-turn-footer
				className="flex items-start gap-1.5 text-[0.92em] text-muted-foreground not-first:mt-2 @2xl/chat:not-first:mt-2.5"
			>
				<Cloud aria-hidden="true" className="h-[1lh] w-3.5 shrink-0" />
				<p data-selectable className="min-w-0 break-words text-pretty">
					{t("agents.chat.cloudStep.sent")}
				</p>
			</div>
		);
	}
	if (step && failure?.asks) {
		// An agent the cloud never started can't move to another account.
		const recoveries = failure.recoveries.filter((kind) => kind !== "switch_account");
		return (
			<div
				data-agent-turn-footer
				className="flex items-start gap-1.5 text-[0.92em] text-muted-foreground not-first:mt-2 @2xl/chat:not-first:mt-2.5"
			>
				<Cloud aria-hidden="true" className="h-[1lh] w-3.5 shrink-0 text-status-warn" />
				<div className="min-w-0">
					<p data-selectable className="break-words text-pretty">
						{check?.other
							? t("agents.chat.cloudStep.other", { name: check.other.name })
							: t(check?.waiting ? "agents.chat.cloudStep.waiting" : failure.asks)}
					</p>
					<ChatTurnFailureActions failure={{ ...failure, recoveries }} onStep={check?.begin}>
						{check?.other && check.newAgent && (
							<Button
								type="button"
								size="xs"
								variant="outline"
								wrap
								className={CHAT_QUIET_ACTION}
								onClick={check.newAgent}
							>
								{t("agents.chat.cloudStep.newAgent", { name: check.other.name })}
							</Button>
						)}
						<Button
							type="button"
							size="xs"
							variant="outline"
							wrap
							className={CHAT_QUIET_ACTION}
							onClick={() => {
								check?.end();
								step.notNow();
							}}
						>
							{t("agents.chat.cloudQuestion.notNow")}
						</Button>
					</ChatTurnFailureActions>
				</div>
			</div>
		);
	}
	const moved = move && (
		<span data-recovery-move className="mt-0.5 basis-full">
			{recoveryMoveText(move)}
		</span>
	);
	const footer = (facts || turn.assistantMarkdown) && (
		<div
			data-agent-turn-footer
			className={`flex flex-wrap items-center gap-x-1.5 text-[0.85em] text-muted-foreground ${
				facts
					? "not-first:mt-2 @2xl/chat:not-first:mt-2.5"
					: "absolute bottom-0 left-0 h-chat-turn"
			}`}
		>
			{worked && (
				<span>{t("agents.chat.workedFor", { duration: worked })}</span>
			)}
			{outcome && (
				<span
					className={
						failure?.atLimit
							? "text-status-warn"
							: turn.state === "failed" && actionable && !repairs && !failure?.unconfirmed
								? "text-destructive"
								: undefined
					}
				>
					{failure
						? t((repairs && failure.passing) || failure.copy, failure.vars)
						: t(`agents.chat.lifecycle.turn_${outcome}`)}
				</span>
			)}
			{turn.assistantMarkdown && (
				<IconButton
					title={t("agents.chat.copyResponse")}
					className="size-5 opacity-0 transition-opacity duration-150 group-hover/turn:opacity-100 focus-visible:opacity-100"
					onClick={() => void copyTextToClipboard(turn.assistantMarkdown)}
				>
					<Copy aria-hidden="true" />
				</IconButton>
			)}
			{!boxed && !repairs && failure && <TurnFailureDetailLine failure={failure} className="text-muted-foreground/80" />}
			{!boxed && moved}
			{!boxed && !repairs && (actionable || again) && failure && (
				<ChatTurnFailureActions failure={failure} clientMessageId={turn.clientMessageId} />
			)}
		</div>
	);
	if (repairs?.fault && repairs.atMs !== undefined) {
		return (
			<>
				<div
					data-agent-turn-repairs
					className="flex flex-wrap items-baseline gap-x-2 gap-y-1 text-[0.85em] text-muted-foreground not-first:mt-2 @2xl/chat:not-first:mt-2.5 [&_[data-slot=button]]:text-[length:inherit]"
				>
					<FaultWait atMs={repairs.atMs} fault={repairs.fault} />
				</div>
				{footer}
			</>
		);
	}
	if (!boxed) return footer;
	return (
		<>
			<div data-agent-failed-turn className="not-first:mt-2 @2xl/chat:not-first:mt-2.5">
				<FailedTurnBox
					slot="chat-failed-turn"
					text={t(boxed.copy, boxed.vars)}
					atMs={boxed.failedAtMs}
					atLimit={boxed.atLimit}
					unconfirmed={boxed.unconfirmed}
					inTranscript
				>
					<TurnFailureDetailLine failure={boxed} className="text-muted-foreground" />
					<UnconfirmedTurnAdvice failure={boxed} clientMessageId={turn.clientMessageId} />
					{moved}
					<ChatTurnFailureActions failure={boxed} clientMessageId={turn.clientMessageId} />
				</FailedTurnBox>
			</div>
			{footer}
		</>
	);
}
