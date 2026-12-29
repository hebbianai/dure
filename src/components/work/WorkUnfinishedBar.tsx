// Quiet bar shown over a conversation's composer when an agent ended, stopped,
// or rested without finishing its work (#4859). Uses the shared neutral WaitBar
// surface and offers "Go on" (reusing useGoOnTarget) and "It's fine" (durable
// backend dismissal synced across windows and devices).
import { useCallback } from "react";
import { useGoOnTarget } from "@/components/agents/chat/useGoOn";
import { WaitBar } from "@/components/team/WaitBar";
import { Button } from "@/components/ui/button";
import {
	unfinishedKey,
	useAgentUnfinished,
	useAgentUnfinishedItem,
} from "@/lib/agents/agentUnfinishedStore";
import { t } from "@/lib/i18n";
import { CHAT_QUIET_ACTION, CHAT_QUIET_LABEL } from "@/lib/ui/chatQuietAction";
import { unfinishedBarParts } from "@/lib/work/unfinishedNotice";

export function WorkUnfinishedBar({
	profile,
	agentId,
}: {
	readonly profile: string;
	readonly agentId: string;
}) {
	const entry = useAgentUnfinishedItem(profile, agentId);
	const key = unfinishedKey(profile, agentId);
	const dismissing = useAgentUnfinished(
		(state) => entry !== undefined && state.dismissing[key] === entry.episode,
	);
	const dismissError = useAgentUnfinished((state) =>
		entry !== undefined && state.dismissError[key]?.episode === entry.episode
			? state.dismissError[key]?.message
			: undefined,
	);
	const goOn = useGoOnTarget(profile, agentId, entry?.episode);
	const dismiss = useCallback(() => {
		if (!entry) return;
		void useAgentUnfinished
			.getState()
			.dismiss(profile, agentId, entry.episode);
	}, [profile, agentId, entry]);

	if (!entry) return null;
	const { headline, detail, lastSentence } = unfinishedBarParts(entry);
	return (
		<WaitBar slot="work-unfinished-bar" tone="neutral" stacked>
			<div className="flex min-w-0 flex-1 flex-col gap-1.5">
				<div className="flex min-w-0 flex-col gap-0.5">
					<p
						role="status"
						className="font-medium text-foreground [overflow-wrap:anywhere]"
					>
						{headline}
						{detail && (
							<span className="font-normal text-muted-foreground">
								{" · "}
								{detail}
							</span>
						)}
					</p>
					{lastSentence && (
						<p className="line-clamp-2 text-meta text-muted-foreground [overflow-wrap:anywhere]">
							{t("agents.row.programQuote", { message: lastSentence })}
						</p>
					)}
					{goOn?.note && (
						<p
							role="alert"
							className="text-meta text-status-error [overflow-wrap:anywhere]"
						>
							{goOn.note}
						</p>
					)}
					{dismissError && (
						<p
							role="alert"
							className="text-meta text-status-error [overflow-wrap:anywhere]"
						>
							{dismissError}
						</p>
					)}
				</div>
				<div className="flex flex-wrap items-center gap-1.5">
					{goOn && (
						<Button
							type="button"
							size="xs"
							variant="outline"
							className={CHAT_QUIET_ACTION}
							disabled={goOn.told || dismissing}
							onClick={() => void goOn.run()}
						>
							{t(
								goOn.told
									? "agents.chat.recovery.wentOn"
									: "work.unfinished.goOn",
							)}
						</Button>
					)}
					<Button
						type="button"
						size="xs"
						variant="ghost"
						className={CHAT_QUIET_LABEL}
						disabled={dismissing}
						aria-busy={dismissing || undefined}
						onClick={dismiss}
					>
						{t("work.unfinished.itsFine")}
					</Button>
				</div>
			</div>
		</WaitBar>
	);
}
