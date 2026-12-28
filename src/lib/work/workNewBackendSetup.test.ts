import { expect, it } from "vitest";
import type { BackendActionRun } from "@/lib/platform/backendActions";
import type { BackendHostRow, HostSetup } from "@/lib/platform/backendHostRows";
import type { SshHostConfig } from "@/types";
import { workNewBackendSetup } from "./workNewBackendSetup";

const host: SshHostConfig = {
	id: "ssh-build",
	name: "Build",
	host: "build.test",
	user: "dev",
	port: 22,
	auth: "auto",
};
const place = { hostId: host.id };
const row = (setup: HostSetup): BackendHostRow => ({
	kind: "host",
	host,
	setup,
});
const offer = row({ kind: "offer", profileId: "build-2" });
const setup = { action: "setup", basis: "absent" } as const;

it("offers the profile chosen for the host, including when it needs setting up again", () => {
	for (const note of [
		undefined,
		{ reason: "gone" },
		{ reason: "moved" },
		{ reason: "ambiguous" },
		{ reason: "shared", twin: "Other" },
	] as const) {
		const chosen = row({ kind: "offer", profileId: "build-2", note });
		expect(workNewBackendSetup(place, chosen, undefined, true)).toEqual({
			host,
			message: "work.new.needsBackend",
			profileId: "build-2",
		});
	}
});

it("keeps the current step without a button until setup finishes, and offers another try on failure", () => {
	const running = {
		...setup,
		phase: "running",
		progress: { stage: "install" },
	} as const;
	const done = { ...setup, phase: "done", version: "0.2.123" } as const;
	const failed: BackendActionRun = {
		...setup,
		phase: "failed",
		failure: "room",
		detail: "full",
	};
	for (const run of [running, done])
		expect(workNewBackendSetup(place, offer, run, true)).toEqual({ host, run });
	expect(workNewBackendSetup(place, offer, failed, true)).toEqual({
		host,
		run: failed,
		profileId: "build-2",
	});
});

it("explains password sign-in and the Windows limit without offering setup", () => {
	const password = row({ kind: "blocked", reason: "password" });
	expect(workNewBackendSetup(place, password, undefined, true)).toEqual({
		host,
		message: "work.new.backendPassword",
	});
	expect(workNewBackendSetup(place, offer, undefined, false)).toEqual({
		host,
		message: "work.new.backendWindows",
	});
});

it("stays silent on this computer, in the cloud, and for an answer about a previous server", () => {
	for (const choices of [
		{ hostId: null },
		{ ...place, cloud: { kind: "cloud" } },
		{ ...place, cloudIfPossible: true },
		{ hostId: "ssh-other" },
	] as const)
		expect(
			workNewBackendSetup(choices, offer, undefined, true),
		).toBeUndefined();
});

it("says nothing while checking, without a readable catalog, or for a backend even when offline", () => {
	const backend = { profileId: "build", remote: null };
	for (const answer of [
		undefined,
		row({ kind: "checking" }),
		row({ kind: "blocked", reason: "unreadable" }),
		{
			kind: "backend",
			host,
			backend: { ...backend, kind: "current", version: "0.2.123" },
		},
		{ kind: "backend", host, backend: { ...backend, kind: "unreachable" } },
	] as const) {
		for (const supported of [true, false])
			expect(
				workNewBackendSetup(place, answer, undefined, supported),
			).toBeUndefined();
	}
});
