// What the app says about the MCP servers of an account's own (#2557).
import { drawnName } from "../../../cli/lib/contracts/drawn-name.mjs";
import { providerAccountDirectoryName } from "@/lib/agents/providers";
import { t } from "@/lib/i18n";
import {
	type AccountServer,
	type AccountServerOutcome,
	copyAccountServers,
} from "@/lib/ipc/dureAccountServers";
import { registerDureProviderCredentialProfile } from "@/lib/ipc/dureProviderCredentialProfile";
import { PROVIDERS, type Provider } from "@/types";

/** Names in one line. They are somebody's text. */
export const serverNames = (servers: readonly { readonly name: string }[]) =>
	servers.map(({ name }) => drawnName(name)).join(", ");

/** What a server runs: a program's name alone can hide it, so the number of
 * its arguments is said as well. */
export function serverRuns({ runs }: AccountServer): string {
	const text = drawnName(runs.text);
	if (runs.kind === "address")
		return text || t("agents.servers.addressNotShown");
	const program = text || t("agents.servers.commandNotShown");
	if (runs.argumentCount === 0) return program;
	return runs.argumentCount === 1
		? t("agents.servers.withOneArgument", { program })
		: t("agents.servers.withArguments", {
				program,
				count: runs.argumentCount,
			});
}

/** Where a server holds values that may be secret, or nothing. */
export function serverHolds({ secretPlaces }: AccountServer): string | undefined {
	if (secretPlaces.length === 0) return undefined;
	const places = secretPlaces.map(({ place, names }) => {
		const setting = drawnName(place) || t("agents.servers.otherSetting");
		return names.length === 0
			? setting
			: `${setting} (${names.map(drawnName).join(", ")})`;
	});
	return t("agents.servers.holds", { places: places.join(", ") });
}

/** The file an account keeps its servers in, such as `config.toml`. */
export const serversFile = (provider: Provider): string =>
	PROVIDERS[provider].configFile?.split("/").pop() ?? "";

/** What a person has to hear about a copy that didn't happen. */
export interface ServersNotCopied {
	readonly servers: readonly string[];
	/** The same, as shown. */
	readonly names: string;
	readonly why: string;
}

const WHY = {
	already_there: "agents.servers.why.alreadyThere",
	changed: "agents.servers.why.changed",
	not_written: "agents.servers.why.notWritten",
} as const satisfies Partial<Record<AccountServerOutcome, string>>;

const notCopied = (
	servers: readonly { readonly name: string }[],
	why: string,
): ServersNotCopied => ({
	servers: servers.map(({ name }) => name),
	names: serverNames(servers),
	why,
});

/** Copies servers a person chose. A copy never throws: what it goes before,
 * such as a switch, happens all the same. */
export async function copyChosenServers(
	{ provider, from }: { provider: Provider; from: string },
	to: { id: string; name: string; dir?: string },
	chosen: readonly AccountServer[],
): Promise<ServersNotCopied[]> {
	if (chosen.length === 0) return [];
	const { id, name, dir } = to;
	try {
		// An account nothing ran on yet is new to the backend, as before a switch.
		if (dir)
			await registerDureProviderCredentialProfile({
				providerId: provider,
				referenceId: id,
				profileDirectoryName: providerAccountDirectoryName({
					id,
					provider,
					name,
					dir,
				}),
			});
		const copied = await copyAccountServers({ provider, from, to: id }, chosen);
		return Object.entries(WHY).flatMap(([outcome, why]) => {
			const servers = copied.filter((it) => it.outcome === outcome);
			return servers.length === 0
				? []
				: [notCopied(servers, t(why))];
		});
	} catch {
		return [notCopied(chosen, t("agents.servers.why.failed"))];
	}
}
