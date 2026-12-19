import { serverHolds, serverRuns } from "@/lib/agents/accountServers";
import { t } from "@/lib/i18n";
import type { AccountServer } from "@/lib/ipc/dureAccountServers";
import { drawnName } from "../../../cli/lib/contracts/drawn-name.mjs";

/** One server in a list to choose from: its name, what it runs, and the places
 * where it holds values that may be secret. A chosen one with an address also
 * says what becomes of a browser login, which Dure neither reads nor copies. */
export function AccountServerText({
	server,
	chosen,
}: {
	server: AccountServer;
	chosen: boolean;
}) {
	const holds = serverHolds(server);
	return (
		<span className="flex min-w-0 flex-1 flex-col text-left">
			<span className="truncate text-xs" title={drawnName(server.name)}>
				{drawnName(server.name)}
			</span>
			<span className="text-meta break-words whitespace-normal text-muted-foreground">
				{serverRuns(server)}
			</span>
			{holds && (
				<span className="text-meta break-words whitespace-normal text-muted-foreground">
					{holds}
				</span>
			)}
			{chosen && server.runs.kind === "address" && (
				<span className="text-meta break-words whitespace-normal text-muted-foreground">
					{t("agents.servers.browserLogin")}
				</span>
			)}
		</span>
	);
}
