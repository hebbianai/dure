import { HUB_COMPUTER_OFFLINE } from "../src/hubQuiet";
import type { HubRow, ServerRow } from "../src/ipc";

const DAY_MS = 24 * 60 * 60 * 1000;
const row = (id: string, box_label: string, quietDays?: number): HubRow => ({
	id,
	box_label,
	endpoint: "192.0.2.12:47821",
	relay_offered: true,
	...(quietDays === undefined ? {} : { offline_since_unix_ms: Date.now() - quietDays * DAY_MS }),
});
const ROWS = {
	working: row("working", "MacBook Pro"),
	laptop: row("laptop", "Studio Mac mini", 4),
	server: {
		...row("server", "build-box", 10),
		account: { user: "dev", host_key_fingerprints: ["SHA256:qa"] },
	},
	long: row("long", "Recording studio Mac mini on the second floor", 4),
} satisfies Record<string, HubRow>;

/** The native listing of two computers using the same SSH alias. */
export function twinServers() {
	const hubs = [row("studio", "Studio Mac"), ROWS.working];
	const servers = hubs.map((hub, index): ServerRow => ({
		id: index ? "dure:mobile:1:build" : "build",
		...(index ? { computer_id: "build" } : {}),
		granted_by: [hub.id],
		label: "build",
		display_label: `build · ${hub.box_label}`,
		display_hub_id: hub.id,
		host: `${hub.id}.example`,
		port: 22,
		username: "dev",
		paired: true,
		host_key_fingerprint: "",
		attach_key_confinement: "forced_command",
		has_attach_key: true,
		has_list_key: false,
	}));
	return { hubs, servers, hostChecks: {}, hubSessions: { studio: { reachable: true }, working: { reachable: true } } };
}

/** Paired computers and their last errors: all but `working` have not answered for days (#2537). */
export function quietHubs(names: readonly (keyof typeof ROWS)[]) {
	const hubs: HubRow[] = names.map((name) => ROWS[name]);
	const errors = Object.fromEntries(
		hubs.map((hub) => [hub.id, hub.offline_since_unix_ms ? HUB_COMPUTER_OFFLINE : ""]),
	);
	return { hubs, errors };
}
