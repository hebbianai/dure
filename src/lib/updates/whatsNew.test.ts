import { describe, expect, it } from "vitest";
import { AppUpdate } from "@/lib/ipc/appUpdateFeed";

const entry = (version: string, pr: number, more: object = {}) => ({ version, pr, area: "work", text: `Change ${pr}`, ...more });
const offered = (whatsNew?: unknown) => new AppUpdate({ rid: 1, currentVersion: "0.3.2", version: "0.3.4", whatsNew }).whatsNew;

describe("what an offered release brings", () => {
	it("is what came after the running version, up to the offered one", () => {
		const list = ["0.3.5", "0.3.4", "0.3.3", "0.3.2", "0.3.1"].map((version, at) => entry(version, at + 1));
		expect(offered(list)?.map(({ version }) => version)).toEqual(["0.3.4", "0.3.3"]);
		// The feed has a list, and only internal changes since.
		expect(offered(list.slice(3))).toEqual([]);
	});

	it("is unknown when the feed has no list", () => {
		for (const nothing of [undefined, null, "text", {}]) expect(offered(nothing)).toBeUndefined();
	});

	it("keeps only what the list can show, as plain lines", () => {
		expect(
			offered([
				entry("0.3.4", 1, { area: "watch", text: " Two\n\u202elines " }),
				entry("0.3.4", 2, { text: "x".repeat(5_000) }),
				entry("0.3.4", -1), entry("0.3.4", 1.5), entry("0.3.4", 3, { text: " " }), entry("0.3.4", 4, { text: 5 }),
				entry("newest", 5), { version: 4 }, null, 7,
			]),
		).toEqual([
			{ version: "0.3.4", pr: 1, area: "elsewhere", text: "Two lines" },
			{ version: "0.3.4", pr: 2, area: "work", text: "x".repeat(300) },
		]);
	});
});
