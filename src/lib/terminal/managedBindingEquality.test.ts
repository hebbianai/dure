import { describe, expect, it } from "vitest";
import {
	sameHmuxManagedLaunchBinding,
	sameLocalManagedGeneration,
	sameLocalManagedLaunchAcrossGenerations,
	sameRemoteManagedBinding,
	sameRemoteManagedLaunchAcrossBridges,
} from "@/lib/terminal/managedBindingEquality";
import type {
	HmuxManagedPaneBindingV1,
	RemoteHmuxManagedPaneBindingV1,
} from "@/lib/terminal/terminalBinding";
import { stopFenceFixture } from "@/test/agentFixtures";

function fence(terminalEpoch = "epoch-1") {
	return stopFenceFixture({ hostInstanceId: "host-1", terminalEpoch });
}

function local(): HmuxManagedPaneBindingV1 {
	return {
		schemaVersion: 1,
		runtime: "hmux_managed_v1",
		source: "local",
		hostId: "local",
		sessionId: "session-1",
		workspaceId: "workspace-1",
		createIdempotencyKey: "create-1",
		backendProfileId: "local-a",
		credentialId: "credential-1",
		credentialGeneration: 2,
		stopFence: fence(),
	};
}

function remote(): RemoteHmuxManagedPaneBindingV1 {
	return {
		schemaVersion: 1,
		runtime: "hmux_managed_v1",
		source: "ssh",
		hostId: "ssh-1",
		sessionId: "session-1",
		workspaceId: "workspace-1",
		createIdempotencyKey: "create-1",
		commandBridgeNonce: "nonce-1",
		backendProfileId: "remote-a",
		credentialId: "credential-1",
		credentialProfileDirectory: ".dure/accounts/credential-1",
		stopFence: fence(),
	};
}

const sessionChanges = [
	["session", { sessionId: "session-2" }],
	["workspace", { workspaceId: "workspace-2" }],
	["create key", { createIdempotencyKey: "create-2" }],
] as const;

describe("sameHmuxManagedLaunchBinding", () => {
	it("accepts the exact launch and ignores the conversation projection", () => {
		expect(sameHmuxManagedLaunchBinding(local(), local())).toBe(true);
		const observed = {
			...local(),
			conversationIdentity: {
				schemaVersion: 1 as const,
				sessionId: "session-1",
				workspaceId: "workspace-1",
				runnerPrincipal: "principal-1",
				runnerInstance: "runner-1",
				channelEpoch: "7",
				hostInstanceId: "host-1",
				terminalEpoch: "epoch-1",
				revision: "1",
				observedThroughOutputSeq: "0",
				providerId: "claude",
				conversationId: "conversation-1",
				source: "provider_event" as const,
			},
		};
		expect(sameHmuxManagedLaunchBinding(observed, local())).toBe(true);
	});

	it.each([
		...sessionChanges,
		["route", { backendProfileId: "local-b" }],
		["credential", { credentialId: "credential-2" }],
		["credential generation", { credentialGeneration: 3 }],
		["stop fence", { stopFence: fence("epoch-2") }],
	] as const)("rejects a changed %s", (_, patch) => {
		expect(
			sameHmuxManagedLaunchBinding({ ...local(), ...patch }, local()),
		).toBe(false);
	});

	it("rejects an invalid or non-local left binding", () => {
		expect(sameHmuxManagedLaunchBinding(undefined, local())).toBe(false);
		expect(
			sameHmuxManagedLaunchBinding({ sessionId: "session-1" }, local()),
		).toBe(false);
		expect(sameHmuxManagedLaunchBinding(remote(), local())).toBe(false);
	});
});

describe("sameLocalManagedLaunchAcrossGenerations", () => {
	it("accepts a refreshed Host generation of the same launch", () => {
		expect(
			sameLocalManagedLaunchAcrossGenerations(
				{ ...local(), stopFence: fence("epoch-2") },
				local(),
			),
		).toBe(true);
	});

	it.each([
		...sessionChanges,
		["route", { backendProfileId: "local-b" }],
		["credential", { credentialId: "credential-2" }],
		["credential generation", { credentialGeneration: 3 }],
	] as const)("rejects a changed %s", (_, patch) => {
		expect(
			sameLocalManagedLaunchAcrossGenerations(
				{ ...local(), ...patch },
				local(),
			),
		).toBe(false);
	});

	it("rejects a missing or remote left binding", () => {
		expect(sameLocalManagedLaunchAcrossGenerations(undefined, local())).toBe(
			false,
		);
		expect(sameLocalManagedLaunchAcrossGenerations(remote(), local())).toBe(
			false,
		);
	});
});

describe("sameLocalManagedGeneration", () => {
	it("accepts a rehost target whose credential and route were re-selected", () => {
		const {
			credentialId: _,
			credentialGeneration: __,
			...uncredentialed
		} = local();
		expect(sameLocalManagedGeneration(uncredentialed, local())).toBe(true);
		expect(
			sameLocalManagedGeneration(
				{ ...local(), credentialId: "credential-2", backendProfileId: "b" },
				local(),
			),
		).toBe(true);
	});

	it.each([
		...sessionChanges,
		["stop fence", { stopFence: fence("epoch-2") }],
	] as const)("rejects a changed %s", (_, patch) => {
		expect(sameLocalManagedGeneration({ ...local(), ...patch }, local())).toBe(
			false,
		);
	});

	it("rejects a missing or remote left binding", () => {
		expect(sameLocalManagedGeneration(undefined, local())).toBe(false);
		expect(sameLocalManagedGeneration(remote(), local())).toBe(false);
	});
});

describe("sameRemoteManagedBinding", () => {
	it("accepts the exact same remote managed generation", () => {
		expect(sameRemoteManagedBinding(remote(), remote())).toBe(true);
	});

	it("rejects a missing or non-remote left binding", () => {
		expect(sameRemoteManagedBinding(undefined, remote())).toBe(false);
		expect(sameRemoteManagedBinding(local(), remote())).toBe(false);
	});

	it.each([
		...sessionChanges,
		["Host", { hostId: "ssh-2" }],
		["command bridge", { commandBridgeNonce: "nonce-2" }],
		["control-plane route", { backendProfileId: "remote-b" }],
		["credential", { credentialId: "credential-2" }],
		[
			"credential locus",
			{ credentialProfileDirectory: ".dure/accounts/other" },
		],
		["stop fence generation", { stopFence: fence("epoch-2") }],
	] as const)("rejects a changed %s", (_, patch) => {
		expect(sameRemoteManagedBinding({ ...remote(), ...patch }, remote())).toBe(
			false,
		);
	});
});

describe("sameRemoteManagedLaunchAcrossBridges", () => {
	it("accepts a replacement rebuilt on the pane's bridge and route", () => {
		expect(
			sameRemoteManagedLaunchAcrossBridges(
				{
					...remote(),
					commandBridgeNonce: "nonce-2",
					backendProfileId: "remote-b",
				},
				remote(),
			),
		).toBe(true);
	});

	it.each([
		...sessionChanges,
		["Host", { hostId: "ssh-2" }],
		["credential", { credentialId: "credential-2" }],
		[
			"credential locus",
			{ credentialProfileDirectory: ".dure/accounts/other" },
		],
		["stop fence generation", { stopFence: fence("epoch-2") }],
	] as const)("rejects a changed %s", (_, patch) => {
		expect(
			sameRemoteManagedLaunchAcrossBridges({ ...remote(), ...patch }, remote()),
		).toBe(false);
	});

	it("rejects a missing or local left binding", () => {
		expect(sameRemoteManagedLaunchAcrossBridges(undefined, remote())).toBe(
			false,
		);
		expect(sameRemoteManagedLaunchAcrossBridges(local(), remote())).toBe(false);
	});
});
