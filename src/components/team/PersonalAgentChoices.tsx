import { AgentActivityGlyph } from "@/components/agents/AgentActivityGlyph";
import { activityLabel } from "@/components/agents/StatusBits";
import { TeamChoiceRow } from "@/components/team/TeamChoiceRow";
import { t } from "@/lib/i18n";
import type { LocalAgent } from "@/lib/team/personalAgents";
import { agentDisplayState } from "@/lib/team/teamNotices";
import { cn } from "@/lib/utils";

/** This computer's agents to choose from for a channel of the personal
 * workspace (#2651), in the order given, each with its live state; then
 * the line that says agents on other computers aren't offered, as they stay
 * out of version 1. Nothing can be chosen while `disabled`. `legend` names
 * the choice; `inset` lines its words up with the rows' icons, as in a list
 * whose headings and rows start there. */
export function PersonalAgentChoices({
	agents,
	chosen,
	disabled = false,
	legend = t("team.personal.agents"),
	inset = false,
	onToggle,
}: {
	agents: readonly LocalAgent[];
	chosen: ReadonlySet<string>;
	disabled?: boolean;
	legend?: string;
	inset?: boolean;
	onToggle(agent: string): void;
}) {
	const words = cn("m-0 text-meta text-muted-foreground", inset && "px-2");
	return (
		<fieldset disabled={disabled} className="m-0 flex min-w-0 flex-col gap-1 border-0 p-0">
			<legend className={cn("mb-1 p-0 text-meta font-medium text-muted-foreground", inset && "px-2")}>
				{legend}
			</legend>
			{agents.length === 0 ? (
				<p className={words}>{t("team.personal.noAgents")}</p>
			) : (
				<ul className="m-0 flex list-none flex-col p-0">
					{agents.map((agent) => {
						const activity = agentDisplayState(agent.state);
						return (
							<li key={agent.id}>
								<TeamChoiceRow
									chosen={chosen.has(agent.id)}
									icon={
										<span aria-hidden="true" className="flex size-4 shrink-0 items-center justify-center">
											<AgentActivityGlyph provider={agent.provider} activity={activity} size={14} />
										</span>
									}
									label={agent.name}
									detail={agent.state ? activityLabel(activity) : undefined}
									onToggle={() => onToggle(agent.id)}
								/>
							</li>
						);
					})}
				</ul>
			)}
			<p className={words}>{t("team.personal.otherBackends")}</p>
		</fieldset>
	);
}
