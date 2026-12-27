import { useEffect, useState } from "react";
import { AccountServerText } from "@/components/agents/AccountServerText";
import { Button } from "@/components/ui/button";
import { Disclosure } from "@/components/ui/disclosure";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
	copyChosenServers,
	type ServersNotCopied,
	serverNames,
	serversFile,
} from "@/lib/agents/accountServers";
import { t } from "@/lib/i18n";
import {
	type AccountServer,
	listAccountServers,
} from "@/lib/ipc/dureAccountServers";
import { openExternalPath } from "@/lib/platform/externalOpen";
import type { AccountProfile } from "@/types";

/** The servers one account alone has, folded under its row, and copying some
 * to another account (#2557). An account without any shows nothing. */
export function AccountServersRow({
	account,
	others,
}: {
	account: AccountProfile;
	others: readonly AccountProfile[];
}) {
	const { provider, id, dir } = account;
	const [servers, setServers] = useState<readonly AccountServer[]>([]);
	// Each tick is for the server as it was shown: by name, its revision. What
	// wasn't copied keeps its tick, unless it changed.
	const [ticked, setTicked] = useState<ReadonlyMap<string, string>>(new Map());
	const [copying, setCopying] = useState(false);
	const [copied, setCopied] = useState<{
		to: string;
		names: string;
		notCopied: readonly ServersNotCopied[];
	}>();
	const [copies, setCopies] = useState(0);
	// Read again after a copy: one that had changed is shown as it is now.
	useEffect(() => {
		let current = true;
		// A backend that predates this, or can't read the file, offers nothing.
		listAccountServers({ provider, from: id }).then(
			(servers) => current && setServers(servers),
			() => current && setServers([]),
		);
		return () => {
			current = false;
		};
	}, [provider, id, copies]);
	if (servers.length === 0) return null;

	const isTicked = ({ name, revision }: AccountServer) =>
		ticked.get(name) === revision;
	const chosen = servers.filter(isTicked);
	const copyTo = async (to: AccountProfile) => {
		setCopying(true);
		const notCopied = await copyChosenServers({ provider, from: id }, to, chosen);
		setCopying(false);
		const failed = new Set(notCopied.flatMap((it) => it.servers));
		const done = chosen.filter((server) => !failed.has(server.name));
		setCopied({ to: to.name, names: serverNames(done), notCopied });
		setTicked(new Map([...ticked].filter(([name]) => failed.has(name))));
		setCopies((count) => count + 1);
	};
	const file = serversFile(provider);
	return (
		<Disclosure
			size="meta"
			// The label starts where the account's name does.
			className="pl-2.5"
			summaryClassName="text-muted-foreground"
			label={
				<span className="flex min-w-0 flex-wrap gap-1.5">
					<span className="whitespace-normal [overflow-wrap:anywhere]">{account.name}</span>
					<span className="shrink-0">
						{servers.length === 1
							? t("settings.accounts.serversHereOne")
							: t("settings.accounts.serversHereMany", {
									count: servers.length,
								})}
					</span>
					<span className="truncate font-normal">{serverNames(servers)}</span>
				</span>
			}
		>
			<div className="flex flex-col gap-2">
				{servers.map((server) => (
					<label key={server.name} className="flex items-start gap-2">
						<input
							type="checkbox"
							className="mt-0.5"
							checked={isTicked(server)}
							disabled={copying}
							onChange={(event) => {
								const next = new Map(ticked);
								if (event.target.checked) next.set(server.name, server.revision);
								else next.delete(server.name);
								setTicked(next);
							}}
						/>
						<AccountServerText
							server={server}
							chosen={isTicked(server)}
						/>
					</label>
				))}
				<div className="flex flex-wrap items-center gap-2">
					{others.length > 0 && (
						<DropdownMenu>
							<DropdownMenuTrigger asChild>
								<Button
									size="sm"
									variant="secondary"
									disabled={chosen.length === 0 || copying}
								>
									{t("settings.accounts.copyServersTo")}
								</Button>
							</DropdownMenuTrigger>
							<DropdownMenuContent align="start" className="w-auto max-w-80">
								{others.map((other) => (
									<DropdownMenuItem
										key={other.id}
										onSelect={() => void copyTo(other)}
									>
										<span className="whitespace-normal [overflow-wrap:anywhere]">{other.name}</span>
									</DropdownMenuItem>
								))}
							</DropdownMenuContent>
						</DropdownMenu>
					)}
					<Button
						size="sm"
						variant="ghost"
						onClick={() => void openExternalPath(`${dir}/${file}`)}
					>
						{t("agents.servers.showIn", { file })}
					</Button>
				</div>
				{copied && (
					<div role="status" className="flex flex-col gap-0.5 text-meta">
						{copied.names && (
							<p className="break-words text-muted-foreground">
								{t("settings.accounts.serversCopied", {
									account: copied.to,
									names: copied.names,
								})}
							</p>
						)}
						{copied.notCopied.map(({ names, why }) => (
							<p key={why} className="break-words text-destructive">
								{t("agents.servers.notCopied", {
									names,
									account: copied.to,
									why,
								})}
							</p>
						))}
					</div>
				)}
			</div>
		</Disclosure>
	);
}
