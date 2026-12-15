import { describe, expect, it } from "vitest";
import type { SshHostConfig } from "@/types";
import {
	isPortForwardSaved,
	normalizeSavedPortForwards,
	savedPortForwardsOf,
	withoutHostsPortForwards,
	withoutSavedPortForward,
	withSavedPortForward,
} from "./savedPortForwards";

const dev = {
	id: "dev",
	name: "dev",
	host: "192.0.2.10",
	port: 22,
	user: "me",
	auth: "key",
	registrationGeneration: "g1",
} satisfies SshHostConfig;
const legacy = { ...dev, id: "legacy", registrationGeneration: undefined };
const web = { remotePort: 3000, remoteAddress: "127.0.0.1" };
const api = { remotePort: 8000, remoteAddress: "::1" };
const kept = (hostId: string, port: typeof web, hostGeneration?: string) => ({
	hostId,
	...(hostGeneration ? { hostGeneration } : {}),
	...port,
});

describe("kept forwards as stored", () => {
	it("keeps the forwards of Hosts saved as they were when each was kept", () => {
		const stored = {
			"dev:3000": kept("dev", web, "g1"),
			"dev:8000": kept("dev", api, "g0"),
			"legacy:3000": kept("legacy", web),
			"removed:3000": kept("removed", web, "g1"),
		};
		expect(normalizeSavedPortForwards(stored, [dev, legacy])).toEqual({
			"dev:3000": kept("dev", web, "g1"),
			"legacy:3000": kept("legacy", web),
		});
		const blank = { ...legacy, registrationGeneration: "" };
		expect(
			normalizeSavedPortForwards(withSavedPortForward({}, blank, web), [blank]),
		).toEqual({ "legacy:3000": kept("legacy", web) });
	});

	it("drops what is not a kept forward", () => {
		expect(
			normalizeSavedPortForwards(
				{
					"dev:0": kept("dev", { ...web, remotePort: 0 }, "g1"),
					"dev:70000": kept("dev", { ...web, remotePort: 70_000 }, "g1"),
					"dev:3000": { ...kept("dev", web, "g1"), localPort: 3000 },
					"dev:8000": kept("dev", { ...api, remoteAddress: "" }, "g1"),
					"dev:9000": kept("dev", web, "g1"),
					"dev:9001": "9001",
				},
				[dev],
			),
		).toEqual({});
		expect(normalizeSavedPortForwards([kept("dev", web, "g1")], [dev])).toEqual(
			{},
		);
		expect(normalizeSavedPortForwards(undefined, [dev])).toEqual({});
	});
});

describe("keeping and forgetting forwards", () => {
	it("keeps a forward with the Host's generation, one per port", () => {
		const saved = withSavedPortForward({}, dev, api);
		const both = withSavedPortForward(saved, legacy, web);
		expect(both).toEqual({
			"dev:8000": kept("dev", api, "g1"),
			"legacy:3000": kept("legacy", web),
		});
		expect(
			withSavedPortForward(both, dev, { ...api, remoteAddress: "127.0.0.1" })[
				"dev:8000"
			],
		).toEqual(kept("dev", { ...api, remoteAddress: "127.0.0.1" }, "g1"));
		expect(savedPortForwardsOf(withSavedPortForward(both, dev, web), "dev")).toEqual(
			[kept("dev", web, "g1"), kept("dev", api, "g1")],
		);
		expect(isPortForwardSaved(both, "dev", 8000)).toBe(true);
		expect(isPortForwardSaved(both, "dev", 3000)).toBe(false);
	});

	it("keeps only where a forward goes, not what the app reported with it", () => {
		expect(
			withSavedPortForward({}, dev, {
				...web,
				localPort: 49_152,
				hostId: "dev",
			} as typeof web),
		).toEqual({ "dev:3000": kept("dev", web, "g1") });
	});

	it("forgets one forward, or every forward of a Host", () => {
		const saved = {
			"dev:3000": kept("dev", web, "g1"),
			"dev:8000": kept("dev", api, "g1"),
			"build:3000": kept("build", web),
		};
		expect(Object.keys(withoutSavedPortForward(saved, "dev", 3000))).toEqual([
			"dev:8000",
			"build:3000",
		]);
		expect(withoutHostsPortForwards(saved, ["dev", "gone"])).toEqual({
			"build:3000": kept("build", web),
		});
	});

	it("answers the same object when nothing changes, so nothing is written", () => {
		const saved = { "dev:3000": kept("dev", web, "g1") };
		expect(withSavedPortForward(saved, dev, { ...web })).toBe(saved);
		expect(withoutSavedPortForward(saved, "dev", 8000)).toBe(saved);
		expect(withoutSavedPortForward(saved, "build", 3000)).toBe(saved);
		expect(withoutHostsPortForwards(saved, ["build"])).toBe(saved);
	});
});
