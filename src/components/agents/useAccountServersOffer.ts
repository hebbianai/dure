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
import { t } from "@/lib/i18n";
import {
	type AccountChoice,
	accountOfLoginId,
} from "@/lib/agents/registeredLoginAccounts";
import {
	type AccountServer,
	listAccountServers,
} from "@/lib/ipc/dureAccountServers";
import { openExternalPath } from "@/lib/platform/externalOpen";
import { showErrorToast } from "@/lib/toast";
import type { Provider } from "@/types";

/** The servers of one account an agent's menu offers to take along. */
export interface AccountServersOffer {
	/** The account they are in. */
	readonly from: string;
	readonly servers: readonly AccountServer[];
	readonly chosen: ReadonlySet<string>;
	readonly toggle: (server: AccountServer) => void;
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

const NONE: ReadonlyMap<string, string> = new Map();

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
	// Each tick is for the server as it was shown: by name, its revision.
	const [ticks, setTicks] = useState({ key, servers: NONE });
	const ticked = ticks.key === key ? ticks.servers : NONE;
	const [copying, setCopying] = useState(false);
	const servers = listed?.key === key ? listed.servers : undefined;

	// What is ticked is for the menu that is open. The next one starts without,
	// so nothing goes along that nobody sees.
	useEffect(() => {
		if (!open) setTicks({ key, servers: NONE });
	}, [open, key]);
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

	const account = (id: string) => accountOfLoginId(accounts, id);
	const name = (id: string) => account(id)?.name ?? id;
	const selected = useMemo(
		() =>
			(servers ?? []).filter(
				(server) => ticked.get(server.name) === server.revision,
			),
		[servers, ticked],
	);

	const copyTo = async (from: string, to: string) => {
		const target = account(to);
		if (!target) return [];
		const notCopied = await copyChosenServers(
			{ provider, from },
			target,
			selected,
		);
		for (const { names, why } of notCopied)
			showErrorToast(
				t("agents.servers.notCopied", { names, account: target.name, why }),
			);
		return notCopied;
	};
	const copyLeft = async (from: string, to: string) => {
		setCopying(true);
		const notCopied = await copyTo(from, to);
		setCopying(false);
		setLeft(agentId, notCopied.length > 0 ? { from, to, notCopied } : undefined);
	};

	const offered = servers && (servers.length > 0 || left?.notCopied.length);
	const dir = from && account(from)?.dir;
	const offer: AccountServersOffer | undefined =
		enabled && from && offered
			? {
					from: name(from),
					servers,
					chosen: new Set(selected.map((server) => server.name)),
					toggle: ({ name, revision }) => {
						const next = new Map(ticked);
						if (next.get(name) === revision) next.delete(name);
						else next.set(name, revision);
						setTicks({ key, servers: next });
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
		const notCopied = from && target ? await copyTo(from, target) : [];
		noteSwitchByHand(agentId, target);
		setLeft(
			agentId,
			from && target && notCopied.length > 0
				? { from, to: target, notCopied }
				: undefined,
		);
		try {
			return await switchAccount();
		} catch (error) {
			noteSwitchByHand(agentId);
			setLeft(agentId, record);
			throw error;
		}
	};

	return { offer, switchTo };
}
