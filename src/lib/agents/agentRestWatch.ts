// This window's one record of when each listed entry came to rest
// (agentIdle's sightings). It lives as long as the window, so a list that
// mounts again carries on timing a rest instead of starting the hour over.
// The Work view feeds it the facts it projects; every sighting is a fact the
// stores held at that moment, so a render React discards loses nothing by
// having recorded it.
import {
	type AgentRestFacts,
	nextRestSightings,
	type RestSighting,
	restingSince,
} from "@/lib/agents/agentIdle";

let sightings: ReadonlyMap<string, RestSighting> = new Map();

/** Records what `entries` read now and returns when each resting one came to
 * rest. */
export function watchRest(
	entries: readonly AgentRestFacts[],
	nowMs = Date.now(),
): ReadonlyMap<string, number> {
	sightings = nextRestSightings(sightings, entries, nowMs);
	const since = new Map<string, number>();
	for (const entry of entries) {
		const at = restingSince(entry, sightings.get(entry.key));
		if (at !== undefined) since.set(entry.key, at);
	}
	return since;
}

export function resetRestWatchForTests(): void {
	sightings = new Map();
}
