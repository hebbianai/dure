import { describe, expect, it } from "vitest";
import { backendHostRows } from "@/lib/platform/backendHostRows";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import type { SshHostConfig } from "@/types";

const host = (
	id: string,
	name: string,
	address: string,
	overrides: Partial<SshHostConfig> = {},
): SshHostConfig => ({
	id,
	name,
	host: address,
	port: 22,
	user: "dure",
	auth: "auto",
	...overrides,
});

const BUILD = host("ssh-build", "Build box", "build.example.test");
const GPU = host("ssh-gpu", "GPU", "gpu.example.test");
const LAPTOP = host("ssh-laptop", "laptop", "laptop.example.test", {
	auth: "password",
});

function backend(
	profileId: string,
	address: string,
	kind: "current" | "outdated" = "current",
	hostId?: string,
): BackendStatus {
	const remote = { host: address, port: 22, user: "dure" };
	const base = {
		profileId,
		remote,
		profile: {
			target: { source: "ssh" as const, hostId: profileId, remote },
			...(hostId === undefined ? {} : { hostId }),
		},
	};
	return kind === "current"
		? { ...base, kind, version: "0.2.131" }
		: { ...base, kind, reason: "features", version: "0.2.90" };
}

describe("the rows of Settings → Backends", () => {
	it("names each backend after its Host, then lists the Hosts without one", () => {
		const rows = backendHostRows(
			[
				backend("build", "build.example.test", "current", "ssh-build"),
				backend("lab", "lab.example.test", "outdated"),
			],
			[GPU, LAPTOP, BUILD],
			["local", "build", "lab"],
		);

		expect(
			rows.map((row) =>
				row.kind === "backend"
					? [row.backend.profileId, row.host?.id]
					: [row.host.id, row.setup],
			),
		).toEqual([
			// What needs the person comes first; a profile with no Host keeps
			// its own name.
			["lab", undefined],
			["build", "ssh-build"],
			["ssh-gpu", { profileId: "gpu" }],
			["ssh-laptop", { blocked: "password" }],
		]);
	});

	it("finds a Host's backend pinned before Hosts were recorded by its address", () => {
		const rows = backendHostRows(
			[backend("old", "build.example.test")],
			[BUILD],
			["old"],
		);

		expect(rows).toEqual([
			expect.objectContaining({ kind: "backend", host: BUILD }),
		]);
	});

	it("gives each Host it can set up a profile ID nothing has yet", () => {
		const twin = host("ssh-twin", "Build box", "twin.example.test");
		const rows = backendHostRows([], [BUILD, twin], ["build-box"]);

		expect(
			rows.map((row) => row.kind === "host" && row.setup),
		).toEqual([{ profileId: "build-box-2" }, { profileId: "build-box-3" }]);
	});
});

describe("a profile ID for a Host", () => {
	const profileIdFor = (name: string, address = "x") => {
		const [row] = backendHostRows([], [host("ssh-x", name, address)], []);
		return row?.kind === "host" && "profileId" in row.setup
			? row.setup.profileId
			: undefined;
	};

	it("is the Host's name as a slug the CLI's --backend takes", () => {
		for (const [name, id] of [
			["Build box", "build-box"],
			["GPU (rented)", "gpu-rented"],
			["  -dev..server_ ", "dev-server"],
			["Ünïcode Höst", "unicode-host"],
			["a".repeat(80), "a".repeat(60)],
		]) {
			expect(profileIdFor(name)).toBe(id);
		}
	});

	it("falls back to the address, then to host, when the name has nothing to keep", () => {
		expect(profileIdFor("개발 서버", "Dev.Example.test")).toBe(
			"dev.example.test",
		);
		expect(profileIdFor("개발", "서버")).toBe("host");
	});
});
