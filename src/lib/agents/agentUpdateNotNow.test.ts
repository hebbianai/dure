import { describe, expect, it } from "vitest";
import {
	answerNotNow,
	normalizeAgentUpdateNotNow,
	offeredReleases,
	offersNewerThan,
} from "@/lib/agents/agentUpdateNotNow";

const offer = (profileId: string, toVersion: string) => ({
	profileId,
	toVersion,
});

describe("Not now on each backend", () => {
	it("remembers the newest release offered on each backend, beside what it saw before", () => {
		const offered = [
			offer("local", "0.2.152"),
			offer("build", "0.2.150"),
			offer("local", "0.2.153"),
		];

		expect(offeredReleases(offered)).toEqual({
			local: "0.2.153",
			build: "0.2.150",
		});
		expect(answerNotNow({ gpu: "0.2.149", build: "0.2.140" }, offered)).toEqual(
			{
				gpu: "0.2.149",
				build: "0.2.150",
				local: "0.2.153",
			},
		);
	});

	it("offers again only a release newer than the one seen on its own backend", () => {
		const seen = { local: "0.2.153", build: "0.2.150" };

		expect(offersNewerThan([offer("build", "0.2.150")], seen)).toBe(false);
		// Older than this computer's, but new on that server.
		expect(offersNewerThan([offer("build", "0.2.151")], seen)).toBe(true);
		expect(offersNewerThan([offer("gpu", "0.2.140")], seen)).toBe(true);
		expect(offersNewerThan([offer("local", "0.2.150")], undefined)).toBe(true);
		expect(offersNewerThan([], seen)).toBe(false);
	});

	it("reads one stored version as this computer's, and drops what the app doesn't write", () => {
		expect(normalizeAgentUpdateNotNow("0.2.150")).toEqual({ local: "0.2.150" });
		expect(
			normalizeAgentUpdateNotNow({ local: "0.2.153", build: "0.2.150" }),
		).toEqual({
			local: "0.2.153",
			build: "0.2.150",
		});
		for (const stored of [
			undefined,
			null,
			"",
			"x".repeat(65),
			["0.2.150"],
			{ "Not A Profile": "0.2.150" },
			{ build: 150 },
			{ build: "" },
			Object.fromEntries(
				Array.from({ length: 65 }, (_, index) => [`b${index}`, "0.2.150"]),
			),
		]) {
			expect(normalizeAgentUpdateNotNow(stored)).toBeUndefined();
		}
	});
});
