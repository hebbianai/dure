import { ActivityDot } from "@/components/agents/StatusBits";
import { useAgentBackgroundWork } from "@/components/agents/useAgentBackgroundWork";
import { useNativeAgentResponseState } from "@/components/agents/useAgentDisplayState";
import { FoldLine } from "@/components/ui/pane-line";
import { backgroundWorkHiddenCount } from "@/lib/agents/backgroundWorkRows";
import {
	backgroundWorkSession,
	sessionWorkRows,
	sessionWorkSummary,
} from "@/lib/agents/chat/backgroundWork";
import { PROVIDER_TASK_STATUS } from "@/lib/agents/providerTaskStatus";
import { t } from "@/lib/i18n";
import type { Agent } from "@/types";

/** What the agent runs inside its own session (its provider's subagents,
 * workflows, background shells and monitors), folded to one line under the
 * agents it manages. Each row names the work, where it stands and when it
 * last did something; work that ended stays beside the work still running.
 * The desktop decides all of it from the provider's records behind the
 * Host's facts, and reads nothing while the Host reports the agent idle. It
 * is read-only, so a quiet line under the rows says how to get parallel
 * work a person can watch and steer. Absent while none of it runs. */
export function WorkBackgroundWork({
	agent,
	now = Date.now,
}: {
	agent: Agent;
	now?: () => number;
}) {
	const { runtime } = useNativeAgentResponseState(agent);
	const list = useAgentBackgroundWork(
		backgroundWorkSession(agent.runtimeBinding),
		runtime?.lifecycle === "running" && runtime.activity === "working",
	);
	const rows = list ? sessionWorkRows(list, now()) : [];
	if (!list || rows.length === 0) return null;
	const hidden = backgroundWorkHiddenCount(list.counts, list.items.length);
	return (
		<FoldLine
			aria-label={t("agents.backgroundWork.label")}
			data-slot="work-background-work"
			// Still, like the managed fold's mark above: it stands for several
			// pieces of work, and the summary beside it names them.
			dot={<ActivityDot activity="working" still decorative />}
			summary={sessionWorkSummary(list, rows)}
			// A short column keeps room for the conversation below. The 4px at the
			// left, which move no row, keep a working mark's ring from being cut.
			rowsClassName="-ml-1 max-h-[min(12rem,30cqh)] pl-1"
		>
			<div className="pb-0.5">
				<ul>
					{rows.map((row) => (
						<li
							key={row.key}
							data-status={row.status}
							className="flex min-w-0 items-center gap-2 py-0.5"
						>
							<ActivityDot
								activity={PROVIDER_TASK_STATUS[row.status].state}
								decorative
								className="size-[5px] shrink-0"
							/>
							<span className="min-w-0 flex-1 truncate text-foreground">
								{row.label}
							</span>
							<span className="shrink-0 text-meta">{row.kindLabel}</span>
							<span className="min-w-28 shrink-0 text-right text-meta whitespace-nowrap">
								{row.when}
							</span>
						</li>
					))}
					{hidden > 0 ? (
						<li className="py-0.5 text-meta">
							{t("agents.backgroundWork.more", { n: hidden })}
						</li>
					) : null}
				</ul>
				<p className="pt-1 text-meta">{t("work.backgroundWork.readOnly")}</p>
			</div>
		</FoldLine>
	);
}
