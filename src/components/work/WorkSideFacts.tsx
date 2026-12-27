import type { ReactNode } from "react";
import {
	CompactionSenders,
	useCompaction,
} from "@/components/agents/chat/CompactionLine";
import { compactionDuration, loadSenders } from "@/lib/agents/compaction";
import { t } from "@/lib/i18n";

/** One fact: its name, and what it is at the row's end. A long one, such as
 * a branch, wraps whole and is never cut. */
export function Fact({
	label,
	children,
	detail,
}: {
	label: string;
	children: ReactNode;
	detail?: ReactNode;
}) {
	return (
		<div
			className={
				detail
					? "flex min-h-8 flex-wrap items-center justify-end gap-x-2 gap-y-0.5 py-1 [contain:inline-size]"
					: "flex min-h-8 items-center justify-between gap-6 py-1"
			}
		>
			<dt className="mr-auto shrink-0 text-muted-foreground">{label}</dt>
			<dd className="m-0 flex min-w-0 justify-end text-right text-foreground [overflow-wrap:anywhere]">
				{children}
			</dd>
			{detail && (
				<dd className="m-0 min-w-0 max-w-full text-right text-meta text-pretty text-muted-foreground">
					{detail}
				</dd>
			)}
		</div>
	);
}

export function CompactionFacts(target: {
	agentId: string;
	profile: string | undefined;
}) {
	const { fact } = useCompaction(target);
	if (!fact) return null;
	const sources = loadSenders(fact, "about");
	return (
		<>
			{fact.todayCount > 0 && (
				<Fact label={t("agents.compaction.todayLabel")}>
					{t(
						fact.todayCount === 1
							? "agents.compaction.onceCount"
							: "agents.compaction.todayCount",
						{ count: fact.todayCount },
					)}
					{fact.todaySeconds > 0 &&
						` · ${compactionDuration(fact.todaySeconds)}`}
				</Fact>
			)}
			{fact.messageCount !== undefined && (
				<Fact
					label={t("agents.compaction.messagesLabel")}
					detail={sources && <CompactionSenders parts={sources} />}
				>
					{fact.messageCount}
				</Fact>
			)}
		</>
	);
}
