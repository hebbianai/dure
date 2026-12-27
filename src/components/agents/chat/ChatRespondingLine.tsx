import { type ReactNode, useLayoutEffect, useState } from "react";
import { useWorkedFor } from "@/components/team/useAgentNow";
import { TextShimmer } from "@/components/ui/text-shimmer";
import { useWorkspaceVisible } from "@/components/workspace/useWorkspaceVisible";
import { formatWorkedDuration } from "@/lib/agents/chat/chatFormat";
import { t } from "@/lib/i18n";

/** Elapsed time since the live turn's user message — the one moving element
 * while the agent works, so waiting has a visible measure. */
function LiveElapsed({ startedAtMs }: { startedAtMs: number }) {
	const [now, setNow] = useState(() => Date.now());
	const visible = useWorkspaceVisible();
	useLayoutEffect(() => {
		if (!visible) return;
		setNow(Date.now());
		const timer = setInterval(() => setNow(Date.now()), 1_000);
		return () => clearInterval(timer);
	}, [visible]);
	return (
		<span className="shrink-0 font-mono text-muted-foreground tabular-nums">
			{formatWorkedDuration(Math.max(0, now - startedAtMs))}
		</span>
	);
}

/** The line under a live turn's last message: `Responding…` while the agent
 * answers, what else is known of it, and the time since the message it
 * answers was sent. */
export function ChatRespondingLine({
	responding,
	compacting,
	sinceMs,
	children,
}: {
	responding: boolean;
	compacting: boolean;
	sinceMs: number | null;
	children?: ReactNode;
}) {
	const elapsed = useWorkedFor(compacting ? sinceMs ?? undefined : undefined);
	if (compacting) {
		return (
			<div className="text-[0.85em] text-muted-foreground">
				<TextShimmer>{t("common.compactingConversation")}</TextShimmer>
				{elapsed && <span className="whitespace-nowrap tabular-nums">{` · ${elapsed}`}</span>}
			</div>
		);
	}
	return (
		<div className="flex min-w-0 items-baseline gap-2 text-[0.85em]">
			{responding && <TextShimmer className="shrink-0">{t("agents.chat.streaming")}</TextShimmer>}
			{children}
			{sinceMs !== null && <LiveElapsed startedAtMs={sinceMs} />}
		</div>
	);
}
