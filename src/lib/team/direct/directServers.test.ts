import { describe, expect, it } from "vitest";
import { directSources } from "@/lib/team/direct/directServers";

const ssh = (id: string, host: string, appHostId?: string) => ({
	id,
	target: {
		source: "ssh" as const,
		hostId: `h-${id}`,
		...(appHostId ? { appHostId } : {}),
		remote: { host, port: 22, user: "me" },
	},
});
const HERE = { id: "local", target: { source: "local" as const, hostId: "local" as const } };
const hosts = [
	{ id: "host-1", name: "build box", host: "10.0.0.1", port: 22, user: "me" },
	{ id: "host-2", name: "other", host: "10.0.0.2", port: 22, user: "me" },
] as never;

const sources = (used: string[], remembered: string[], profiles: Parameters<typeof directSources>[0]["profiles"]) =>
	directSources({ used: new Set(used), remembered, profiles, hosts });

describe("the backends whose conversations are in the list", () => {
	it("are this computer's, each that runs an agent of this app, and each whose conversations were shown", () => {
		const profiles = [HERE, ssh("build", "10.0.0.1", "host-1"), ssh("other", "10.0.0.2"), ssh("unused", "10.0.0.3")];
		expect(sources(["local", "build"], ["other"], profiles)).toEqual([
			{ profile: "local" },
			{ profile: "build", server: "build box" },
			{ profile: "other", server: "other" },
		]);
	});

	it("are none whose connection was removed, though an agent or the app's memory still names it", () => {
		expect(sources(["gone"], ["gone-too"], [HERE])).toEqual([{ profile: "local" }]);
	});

	it("name a server that has no Host here by its address", () => {
		expect(sources(["build"], [], [ssh("build", "10.0.0.9")])).toEqual([
			{ profile: "local" },
			{ profile: "build", server: "10.0.0.9" },
		]);
	});

	it("are one for a server that two profiles reach, the one with the agents", () => {
		const twice = [ssh("first", "10.0.0.1", "host-1"), ssh("second", "10.0.0.1", "host-1")];
		expect(sources(["second"], ["first"], twice)).toEqual([
			{ profile: "local" },
			{ profile: "second", server: "build box" },
		]);
		// Another person on that address is another backend.
		const others = [twice[0], { ...twice[1], target: { ...twice[1].target, remote: { host: "10.0.0.1", port: 22, user: "you" } } }];
		expect(sources(["second", "first"], [], others)).toHaveLength(3);
	});
});
