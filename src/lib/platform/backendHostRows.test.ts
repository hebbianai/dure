import { describe, expect, it } from "vitest";
import type { DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";
import {
	type BackendCatalog,
	backendHostRows,
	whyNoBackend,
} from "@/lib/platform/backendHostRows";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";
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

const profile = (
	id: string,
	address: string,
	hostId?: string,
): DureBackendProfileSummary =>
	testDureBackendProfile(id, "ssh", {
		target: {
			source: "ssh",
			hostId: id,
			...(hostId === undefined ? {} : { appHostId: hostId }),
			remote: { host: address, port: 22, user: "dure" },
		},
	});

const read = (...profiles: DureBackendProfileSummary[]): BackendCatalog => ({
	kind: "read",
	profiles,
});

function status(
	profileId: string,
	kind: "current" | "outdated" | "gone" | "replaced" | "unreachable" = "current",
): BackendStatus {
	const base = { profileId, remote: null };
	if (kind === "gone" || kind === "replaced" || kind === "unreachable")
		return { ...base, kind };
	return kind === "current"
		? { ...base, kind, version: "0.2.131" }
		: { ...base, kind, reason: "features", version: "0.2.90" };
}

const summary = (rows: ReturnType<typeof backendHostRows>) =>
	rows.map((row) =>
		row.kind === "backend"
			? [row.backend.profileId, row.host?.id]
			: [row.host.id, row.setup],
	);

it("refuses an SSH config alias on Windows alone, and a password everywhere", () => {
	const alias = { ...BUILD, sshConfigAlias: "build", followsSshConfig: true } as const;
	expect(whyNoBackend(alias, "windows")).toBe("ssh_config");
	expect(whyNoBackend(alias, "linux")).toBeUndefined();
	// Only imported from there: it is dialled as saved.
	expect(whyNoBackend({ ...BUILD, followsSshConfig: undefined }, "windows")).toBeUndefined();
	expect(whyNoBackend(LAPTOP, "windows")).toBe("password");
	expect(whyNoBackend(LAPTOP, "macos")).toBe("password");
});

describe("the rows of Settings → Backends", () => {
	it("names each backend after its Host, then lists the Hosts without one", () => {
		const rows = backendHostRows(
			[status("build"), status("lab", "outdated")],
			read(
				profile("build", "build.example.test", "ssh-build"),
				profile("lab", "lab.example.test"),
			),
			[GPU, LAPTOP, BUILD],
			["local"],
		);

		expect(summary(rows)).toEqual([
			// What needs the person comes first; a profile with no Host keeps
			// its own name.
			["lab", undefined],
			["build", "ssh-build"],
			["ssh-gpu", { kind: "offer", profileId: "gpu" }],
			["ssh-laptop", { kind: "blocked", reason: "password" }],
		]);
	});

	it("says no Host lacks a backend until the catalog is read, and why when it can't be", () => {
		const backends = [status("build")];
		expect(
			summary(backendHostRows(backends, { kind: "reading" }, [BUILD, GPU], [])),
		).toEqual([["build", undefined]]);
		expect(
			summary(backendHostRows(backends, { kind: "unreadable" }, [BUILD, GPU], [])),
		).toEqual([
			["build", undefined],
			["ssh-build", { kind: "blocked", reason: "unreadable" }],
			["ssh-gpu", { kind: "blocked", reason: "unreadable" }],
		]);
	});

	it("shows a Host whose backend the watch hasn't read yet as being checked", () => {
		const rows = backendHostRows(
			[],
			read(profile("build", "build.example.test", "ssh-build")),
			[BUILD],
			[],
		);
		expect(summary(rows)).toEqual([["ssh-build", { kind: "checking" }]]);
	});

	it("finds a backend pinned before Hosts were recorded by its address", () => {
		const rows = backendHostRows(
			[status("old")],
			read(profile("old", "build.example.test")),
			[BUILD],
			[],
		);
		expect(summary(rows)).toEqual([["old", "ssh-build"]]);
	});

	it("offers Set up again where the backend was set up for an earlier address, or several reach the Host", () => {
		const moved = backendHostRows(
			[status("build")],
			read(profile("build", "old-build.example.test", "ssh-build")),
			[BUILD],
			[],
		);
		expect(summary(moved)).toEqual([
			["build", undefined],
			["ssh-build", { kind: "offer", profileId: "build-box", note: { reason: "moved" } }],
		]);

		const ambiguous = backendHostRows(
			[status("one"), status("two")],
			read(
				profile("one", "build.example.test"),
				profile("two", "build.example.test"),
			),
			[BUILD],
			[],
		);
		expect(summary(ambiguous)).toEqual([
			["one", undefined],
			["two", undefined],
			["ssh-build", { kind: "offer", profileId: "build-box", note: { reason: "ambiguous" } }],
		]);
	});

	it("says why a Host whose backend is gone can't have one again", () => {
		const password: SshHostConfig = { ...BUILD, auth: "password" };
		const rows = backendHostRows(
			[status("build", "gone")],
			read(profile("build", "build.example.test", "ssh-build")),
			[password],
			[],
		);
		expect(summary(rows)).toEqual([["ssh-build", { kind: "blocked", reason: "password", profileId: "build" }]]);
	});

	it("offers Set up again, as the profile it has, on a Host whose backend is gone, before the quiet Hosts", () => {
		expect(
			summary(
				backendHostRows(
					[status("build", "gone"), status("stray", "gone")],
					read(
						profile("build", "build.example.test", BUILD.id),
						profile("stray", "stray.example.test"),
					),
					[GPU, BUILD],
					[],
				),
			),
		).toEqual([
			[
				BUILD.id,
				{ kind: "offer", profileId: "build", note: { reason: "gone" } },
			],
			// It serves no Host here, so there is none to set it up on.
			["stray", undefined],
			[GPU.id, { kind: "offer", profileId: "gpu" }],
		]);
	});

	it("keeps the Host's row while it is set up again, until its backend answers", () => {
		const rowOf = (
			kind: Parameters<typeof status>[1],
			settingUp: boolean,
		) =>
			backendHostRows(
				[status("build", kind)],
				read(profile("build", "build.example.test", BUILD.id)),
				[BUILD],
				[],
				(hostId) => settingUp && hostId === BUILD.id,
			).map(({ kind: shown }) => shown);
		for (const kind of ["gone", "unreachable", "replaced"] as const)
			expect(rowOf(kind, true)).toEqual(["host"]);
		expect(rowOf("current", true)).toEqual(["backend"]);
		expect(rowOf("replaced", false)).toEqual(["backend"]);
	});

	it("offers Set up on a Host whose address another Host's backend has, and leaves that backend's row as it is", () => {
		const twin = host("ssh-build-2", "Build box 2", "build.example.test");
		const linked = profile("build", "build.example.test", "ssh-build");
		const offered = {
			kind: "offer",
			profileId: "build-box-2",
			note: { reason: "shared", twin: "Build box" },
		};
		expect(
			summary(
				backendHostRows([status("build")], read(linked), [BUILD, twin], []),
			),
		).toEqual([
			["build", "ssh-build"],
			["ssh-build-2", offered],
		]);
		// Until the watch lists it, the Host's own row waits for it.
		expect(
			summary(backendHostRows([], read(linked), [BUILD, twin], [])),
		).toEqual([
			["ssh-build", { kind: "checking" }],
			["ssh-build-2", offered],
		]);
		// Set up for both, each Host has its own row.
		expect(
			summary(
				backendHostRows(
					[status("build"), status("build-2")],
					read(linked, profile("build-2", "build.example.test", "ssh-build-2")),
					[BUILD, twin],
					[],
				),
			),
		).toEqual([
			["build", "ssh-build"],
			["build-2", "ssh-build-2"],
		]);
		// One pinned before Hosts were recorded could be either's: both may
		// set it up.
		expect(
			summary(
				backendHostRows(
					[status("old")],
					read(profile("old", "build.example.test")),
					[BUILD, twin],
					[],
				),
			),
		).toEqual([
			["old", undefined],
			[
				"ssh-build",
				{ ...offered, profileId: "build-box", note: { reason: "shared", twin: "Build box 2" } },
			],
			["ssh-build-2", offered],
		]);
	});

	it("gives each Host it can set up a profile ID nothing has yet", () => {
		const twin = host("ssh-twin", "Build box", "twin.example.test");
		const rows = backendHostRows(
			[],
			read(profile("build-box", "elsewhere.example.test")),
			[BUILD, twin],
			[],
		);

		expect(rows.map((row) => row.kind === "host" && row.setup)).toEqual([
			{ kind: "offer", profileId: "build-box-2" },
			{ kind: "offer", profileId: "build-box-3" },
		]);
	});

	it("takes a profile ID from the Host's name, else its address, else host", () => {
		const offered = (name: string, address: string) => {
			const [row] = backendHostRows([], read(), [host("ssh-x", name, address)], []);
			return row?.kind === "host" && row.setup.kind === "offer"
				? row.setup.profileId
				: undefined;
		};
		expect(offered("GPU (rented)", "x")).toBe("gpu-rented");
		expect(offered("개발 서버", "Dev.Example.test")).toBe("dev.example.test");
		expect(offered("개발", "서버")).toBe("host");
	});
});
