import type { ReactNode } from "react";
import { useAgentLoad } from "@/components/agents/chat/AgentLoadLine";
import { compactionDuration, loadSenderRows } from "@/lib/agents/agentLoad";
import { messageLang, t } from "@/lib/i18n";

/** One fact: its name, and what it is at the row's end. A long one, such as
 * a branch, wraps whole and is never cut. */
export function Fact({
	label,
	children,
}: {
	label: string;
	children: ReactNode;
}) {
	return (
		<div className="flex min-h-8 items-center justify-between gap-6 py-1">
			<dt className="mr-auto shrink-0 text-muted-foreground">{label}</dt>
			<dd className="m-0 flex min-w-0 justify-end text-right text-foreground [overflow-wrap:anywhere]">
				{children}
			</dd>
		</div>
	);
}

export function AgentLoadFacts(target: {
	agentId: string;
	profile: string | undefined;
	terminal?: boolean;
}) {
	const { fact } = useAgentLoad(target);
	if (!fact) return null;
	return (
		<>
			{fact.todayCompactionCount > 0 && (
				<Fact label={t("agents.compaction.todayLabel")}>
					{t(
						fact.todayCompactionCount === 1
							? "agents.compaction.onceCount"
							: "agents.compaction.todayCount",
						{ count: fact.todayCompactionCount },
					)}
					{fact.todayHeldUpSeconds > 0 &&
						` · ${compactionDuration(fact.todayHeldUpSeconds)}`}
				</Fact>
			)}
			{fact.messageCount !== undefined && (
				<Fact label={t("agents.compaction.messagesLabel")}>
					{fact.messageCount}
				</Fact>
			)}
			{loadSenderRows(fact, target.terminal).map(({ label, count }, rank) => (
				<div
					key={rank}
					className="flex items-baseline justify-between gap-6 py-0.5 text-meta text-muted-foreground"
				>
					<dt
						lang={messageLang(label)}
						className="min-w-0 text-pretty wrap-anywhere"
					>
						{label}
					</dt>
					<dd className="m-0 shrink-0 text-right tabular-nums">{count}</dd>
				</div>
			))}
		</>
	);
}
