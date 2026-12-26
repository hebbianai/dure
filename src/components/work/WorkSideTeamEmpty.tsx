import {
	useAgentRowTitles,
	useAgentServerNames,
} from "@/components/agents/useAgentRowFacts";
import { Button } from "@/components/ui/button";
import { WholeWords } from "@/components/ui/whole-words";
import { useTeamUnmanagedServerAgents } from "@/components/work/useWorkSideTeam";
import { chooseAgentManagers } from "@/lib/agents/agentManagerChoiceState";
import { reportAgentManagerMoveFailures } from "@/lib/agents/agentManagerMoveReport";
import { listOf, t } from "@/lib/i18n";

/** The Team tab with no job to list. Where this repository's agents on a
 * server have no manager, it says so and offers to put them under this agent,
 * saying what the Move under menu says of the same move: only the list
 * changes (#3557). Otherwise it only says that there is no job yet. */
export function WorkSideTeamEmpty({ leadAgentId }: { leadAgentId: string }) {
	const unmanaged = useTeamUnmanagedServerAgents(leadAgentId);
	const titles = useAgentRowTitles(unmanaged);
	const servers = useAgentServerNames(unmanaged);
	const why =
		unmanaged.length === 1
			? t("work.side.team.unmanagedOne", {
					agent: titles[0] ?? "",
					server: servers[0] ?? "",
				})
			: t("work.side.team.unmanagedMany", {
					n: unmanaged.length,
					servers: listOf([
						...new Set(servers.filter((server) => server !== undefined)),
					]),
				});
	const moveUnder = () => {
		void chooseAgentManagers(unmanaged, { agentId: leadAgentId }).then(
			reportAgentManagerMoveFailures,
		);
	};

	return (
		<div
			data-slot="work-side-team"
			className="flex min-h-0 flex-1 flex-col items-center justify-center gap-3 p-6 text-center text-xs text-muted-foreground"
		>
			{unmanaged.length === 0 ? (
				t("work.side.team.empty")
			) : (
				<>
					<p className="m-0 max-w-full break-words">
						<WholeWords text={why} />
					</p>
					<Button variant="outline" size="sm" wrap onClick={moveUnder}>
						{t("work.side.team.moveUnder")}
					</Button>
					<p className="m-0 max-w-full text-meta">
						{t("work.side.team.moveUnderNote")}
					</p>
				</>
			)}
		</div>
	);
}
