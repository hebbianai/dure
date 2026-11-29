import { afterEach, describe, expect, it } from "vitest";
import {
	resetRestWatchForTests,
	watchRest,
} from "@/lib/agents/agentRestWatch";

afterEach(resetRestWatchForTests);

describe("watchRest", () => {
	it("carries a rest from one look to the next, so a list that mounts again goes on timing it", () => {
		watchRest([{ key: "a", state: "working" }], 100);
		expect([...watchRest([{ key: "a", state: "waiting" }], 200)]).toEqual([["a", 200]]);
		// Another look, from a list just mounted, finds the rest already timed.
		expect([...watchRest([{ key: "a", state: "waiting" }], 900)]).toEqual([["a", 200]]);
	});

	it("returns only the entries that rest", () => {
		expect([
			...watchRest(
				[
					{ key: "busy", state: "working" },
					{ key: "found", state: "unknown", activityAt: 10 },
					{ key: "unprojected", state: undefined },
				],
				100,
			),
		]).toEqual([["found", 10]]);
	});
});
