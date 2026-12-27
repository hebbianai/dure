import { HUB_COMPUTER_OFFLINE } from "../src/hubQuiet";
import type { HubRow } from "../src/ipc";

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

/** Paired computers and their last errors: all but `working` have not answered for days (#2537). */
export function quietHubs(names: readonly (keyof typeof ROWS)[]) {
	const hubs: HubRow[] = names.map((name) => ROWS[name]);
	const errors = Object.fromEntries(
		hubs.map((hub) => [hub.id, hub.offline_since_unix_ms ? HUB_COMPUTER_OFFLINE : ""]),
	);
	return { hubs, errors };
}
