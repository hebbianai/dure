// The SSH config list's wiring: where each alias goes, read again for each
// scan of the config, so its rows can name the route before they are clicked.
import { useEffect, useState } from "react";
import { createKeyedConcurrencyLimit } from "@/lib/scheduling/keyedConcurrencyLimit";
import {
	readSshConfigAliasRoute,
	type SshAliasRoute,
} from "@/lib/ssh/sshConfigAliasRoute";
import type { SshConfigScan } from "@/types";

/** Each read runs `ssh -G`, so a long config is read a few aliases at a time,
 *  however many scans and lists in this window ask at once. */
const READS = "ssh -G";
const readLimit = createKeyedConcurrencyLimit(4);

/** Where each alias of `scan` goes, by alias. A row read for an earlier scan
 *  keeps its route until the new read answers, so nothing flickers on
 *  refresh; one the config dropped goes. */
export function useSshConfigAliasRoutes(
	scan: SshConfigScan | null,
): ReadonlyMap<string, SshAliasRoute> {
	const [routes, setRoutes] = useState<ReadonlyMap<string, SshAliasRoute>>(
		() => new Map(),
	);
	useEffect(() => {
		const aliases = new Set(
			scan?.files.flatMap((file) => file.hosts.map((host) => host.alias)) ?? [],
		);
		setRoutes((known) => new Map([...known].filter(([alias]) => aliases.has(alias))));
		let current = true;
		// A read still waiting when the scan changes is not started.
		const read = async (alias: string) =>
			current ? readSshConfigAliasRoute(alias) : undefined;
		for (const alias of aliases) {
			void readLimit(READS, () => read(alias)).then((route) => {
				if (current && route) setRoutes((known) => new Map(known).set(alias, route));
			});
		}
		return () => {
			current = false;
		};
	}, [scan]);
	return routes;
}
