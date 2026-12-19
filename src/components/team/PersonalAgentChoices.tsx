import { AgentActivityGlyph } from "@/components/agents/AgentActivityGlyph";
import { activityLabel } from "@/components/agents/StatusBits";
import { TeamChoiceRow } from "@/components/team/TeamChoiceRow";
import { t } from "@/lib/i18n";
import type { LocalAgent } from "@/lib/team/personalAgents";
import { agentDisplayState } from "@/lib/team/teamNotices";

/** This computer's agents to choose from for a channel of the personal
 * workspace (#2651), in the order given, each with its live state; then
 * the line that says agents on other computers aren't offered, as they stay
 * out of version 1. Nothing can be chosen while `disabled`; `legend` names
 * the choice. The rows' icons stand where the words above and below them
 * start, and past about eight rows the list scrolls on its own, a part of
 * the next row showing there is more, so a long one never pushes the rest
 * out of reach. */
export function PersonalAgentChoices({
	agents,
	chosen,
	disabled = false,
	legend = t("team.personal.agents"),
	onToggle,
}: {
	agents: readonly LocalAgent[];
	chosen: ReadonlySet<string>;
	disabled?: boolean;
	legend?: string;
	onToggle(agent: string): void;
}) {
	return (
		<fieldset disabled={disabled} className="m-0 flex min-w-0 flex-col gap-1 border-0 p-0">
			<legend className="mb-1 p-0 text-meta font-medium text-muted-foreground">{legend}</legend>
			{agents.length === 0 ? (
				<p className="m-0 text-meta text-muted-foreground">{t("team.personal.noAgents")}</p>
			) : (
				<ul className="-mx-2 my-0 flex max-h-60 list-none flex-col overflow-y-auto p-0">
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
			<p className="m-0 text-meta text-muted-foreground">{t("team.personal.otherBackends")}</p>
		</fieldset>
	);
}
