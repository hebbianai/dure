import { useEffect, useMemo, useState } from "react";
import {
	copyChosenServers,
	type ServersNotCopied,
	serversFile,
} from "@/lib/agents/accountServers";
import {
	noteSwitchByHand,
	useAccountServersLeft,
} from "@/lib/agents/accountServersLeft";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import {
	type AccountServer,
	listAccountServers,
} from "@/lib/ipc/dureAccountServers";
import { openExternalPath } from "@/lib/platform/externalOpen";
import type { Provider } from "@/types";

/** The servers of one account an agent's menu offers to take along. */
export interface AccountServersOffer {
	/** The account they are in. */
	readonly from: string;
	readonly servers: readonly AccountServer[];
	readonly chosen: ReadonlySet<string>;
	readonly toggle: (name: string) => void;
	/** The file they are in, and opening it, when the account is this app's. */
	readonly file?: { readonly name: string; readonly open: () => void };
	/** The agent has left that account already. */
	readonly left?: {
		readonly to: string;
		readonly notCopied: readonly ServersNotCopied[];
		readonly copying: boolean;
		readonly copy: () => void;
		readonly close: () => void;
	};
}

const NONE: ReadonlySet<string> = new Set();

/** What the account menu of an agent on this computer offers (#2557): the
 * servers that stay behind at a switch, and after one Dure made by itself, or
 * a copy that failed, those that did. `switchTo` copies what is ticked and
 * then switches. A copy never holds a switch up or stops it. */
export function useAccountServersOffer({
	agentId,
	provider,
	accounts,
	currentId,
	enabled,
	open,
}: {
	agentId: string;
	provider: Provider;
	accounts: readonly AccountChoice[];
	currentId: string | null;
	enabled: boolean;
	open: boolean;
}) {
	const record = useAccountServersLeft((state) => state.byAgent[agentId]);
	const setLeft = useAccountServersLeft((state) => state.set);
	const left = record?.to === currentId ? record : undefined;
	const from = left?.from ?? currentId ?? undefined;
	const to = left?.to;
	const key = `${provider} ${from} ${to}`;
	const [listed, setListed] = useState<{
		key: string;
		servers: readonly AccountServer[];
	}>();
	const [ticked, setTicked] = useState<{
		key: string;
		names: ReadonlySet<string>;
	}>();
	const [copying, setCopying] = useState(false);
	const servers = listed?.key === key ? listed.servers : undefined;
	const chosen = ticked?.key === key ? ticked.names : NONE;

	useEffect(() => {
		if (!enabled || !open || !from) return;
		let current = true;
		// Without an answer there is nothing to offer, and the menu is as it was.
		listAccountServers({ provider, from, to }).then(
			(servers) => current && setListed({ key, servers }),
			() => current && setListed({ key, servers: [] }),
		);
		return () => {
			current = false;
		};
	}, [enabled, open, provider, from, to, key]);

	const name = (id: string) =>
		accounts.find((account) => account.id === id)?.name ?? id;
	const selected = useMemo(
		() => (servers ?? []).filter((server) => chosen.has(server.name)),
		[servers, chosen],
	);

	const copyLeft = async (from: string, to: string) => {
		setCopying(true);
		const notCopied = await copyChosenServers({ provider, from, to }, selected);
		setCopying(false);
		setLeft(agentId, notCopied.length > 0 ? { from, to, notCopied } : undefined);
	};

	const offered = servers && (servers.length > 0 || left?.notCopied.length);
	const dir = accounts.find((account) => account.id === from)?.dir;
	const offer: AccountServersOffer | undefined =
		enabled && from && offered
			? {
					from: name(from),
					servers,
					chosen,
					toggle: (server) => {
						const names = new Set(chosen);
						if (!names.delete(server)) names.add(server);
						setTicked({ key, names });
					},
					...(dir
						? {
								file: {
									name: serversFile(provider),
									open: () =>
										void openExternalPath(`${dir}/${serversFile(provider)}`),
								},
							}
						: {}),
					...(left
						? {
								left: {
									to: name(left.to),
									notCopied: left.notCopied,
									copying,
									copy: () => void copyLeft(left.from, left.to),
									close: () => setLeft(agentId, undefined),
								},
							}
						: {}),
				}
			: undefined;

	const switchTo = async (
		target: string | null,
		switchAccount: () => Promise<unknown>,
	) => {
		const goAlong = !left && from && target ? selected : [];
		const notCopied =
			from && target
				? await copyChosenServers({ provider, from, to: target }, goAlong)
				: [];
		const forget = noteSwitchByHand(agentId, target);
		setLeft(
			agentId,
			from && target && notCopied.length > 0
				? { from, to: target, notCopied }
				: undefined,
		);
		try {
			return await switchAccount();
		} catch (error) {
			forget();
			throw error;
		}
	};

	return { offer, switchTo };
}
