import { describe, expect, it, vi } from "vitest";
import {
	hasLocalAgentOrTerminal,
	type LocalNetworkAgentSample,
	requestSettingsLocalNetwork,
} from "@/lib/settings/localNetworkNotice";

function layoutWithPanels(
	panels: Record<string, { id: string; contentComponent: string; params: Record<string, unknown> }>,
) {
	return {
		grid: {
			root: {
				type: "branch",
				data: [{ type: "leaf", data: { views: Object.keys(panels) } }],
			},
		},
		panels,
	};
}

describe("hasLocalAgentOrTerminal", () => {
	it("returns false when there are no agents or terminals", () => {
		expect(hasLocalAgentOrTerminal([], {})).toBe(false);
	});

	it("returns false when only SSH agents and SSH terminals exist", () => {
		const sshAgents: LocalNetworkAgentSample[] = [
			{
				projectId: "proj-ssh",
				sessionKind: "pty",
				runtimeBinding: {
					schemaVersion: 1,
					runtime: "hmux_managed_v1",
					source: "ssh",
					hostId: "box-1",
					backendProfileId: "remote-1",
					sessionId: "s-ssh",
					workspaceId: "w-ssh",
					createIdempotencyKey: "k-ssh",
					commandBridgeNonce: "n-ssh",
				},
			},
			{
				projectId: "proj-local",
				sessionKind: "pty",
				interactionProfile: {
					schemaVersion: 1,
					kind: "structured_protocol",
					backendProfileId: "remote-1",
					interactionSessionId: "s-chat-ssh",
				},
			},
			{
				projectId: "proj-ssh",
				sessionKind: "pty",
			},
			{
				// Legacy SSH agent without runtimeBinding or matching SSH project.
				projectId: "proj-unknown",
				sessionKind: "ssh",
			},
		];
		const sshLayouts = {
			space1: layoutWithPanels({
				p1: {
					id: "p1",
					contentComponent: "terminal",
					params: {
						binding: {
							schemaVersion: 1,
							runtime: "hmux_standalone_v1",
							source: "ssh",
							hostId: "box-1",
							sessionId: "s-ssh-1",
							workspaceId: "w-ssh-1",
							commandBridgeNonce: "nonce-1",
						},
					},
				},
				p2: {
					id: "p2",
					contentComponent: "terminal",
					params: { binding: { source: "ssh", hostId: "box-1" } },
				},
				p3: {
					id: "p3",
					contentComponent: "terminal",
					params: { hostId: "box-1" },
				},
				p4: {
					id: "p4",
					contentComponent: "ssh",
					params: {},
				},
			}),
		};
		expect(
			hasLocalAgentOrTerminal(sshAgents, sshLayouts, [
				{ id: "proj-ssh", kind: "ssh" },
				{ id: "proj-local", kind: "local" },
			]),
		).toBe(false);
	});

	it("returns true for a local terminal or Chat agent", () => {
		const localTerminalAgent: LocalNetworkAgentSample = {
			projectId: "proj-local",
			sessionKind: "pty",
			runtimeBinding: {
				schemaVersion: 1,
				runtime: "hmux_managed_v1",
				source: "local",
				hostId: "local",
				sessionId: "s-local",
				workspaceId: "w-local",
			},
		};
		const localChatAgent: LocalNetworkAgentSample = {
			projectId: "proj-local",
			sessionKind: "pty",
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "local",
				interactionSessionId: "s-chat",
			},
		};
		expect(hasLocalAgentOrTerminal([localTerminalAgent], {})).toBe(true);
		expect(hasLocalAgentOrTerminal([localChatAgent], {})).toBe(true);
		// Older persisted agents without sessionKind still classify safely.
		expect(hasLocalAgentOrTerminal([{ projectId: "proj-local" }], {})).toBe(
			true,
		);
	});

	it("returns true for a local terminal pane in a saved layout", () => {
		const layouts = {
			space1: layoutWithPanels({
				t1: {
					id: "t1",
					contentComponent: "terminal",
					params: { binding: { source: "local" } },
				},
			}),
		};
		expect(hasLocalAgentOrTerminal([], layouts)).toBe(true);
	});
});

describe("requestSettingsLocalNetwork", () => {
	it("uses the backend probe and marks the notice answered when under the starter", async () => {
		const requestViaBackend = vi.fn().mockResolvedValue({
			underStarter: true,
			sent: false,
		});
		const requestViaApp = vi.fn().mockResolvedValue(undefined);
		const onStarterRequested = vi.fn();

		const outcome = await requestSettingsLocalNetwork({
			requestViaBackend,
			requestViaApp,
			onStarterRequested,
		});

		expect(outcome).toBe("starter");
		expect(requestViaBackend).toHaveBeenCalledTimes(1);
		expect(onStarterRequested).toHaveBeenCalledTimes(1);
		expect(requestViaApp).not.toHaveBeenCalled();
	});

	it("falls back to the desktop app prompt when the backend is not under the starter", async () => {
		const requestViaBackend = vi.fn().mockResolvedValue({
			underStarter: false,
			sent: false,
		});
		const requestViaApp = vi.fn().mockResolvedValue(undefined);
		const onStarterRequested = vi.fn();

		const outcome = await requestSettingsLocalNetwork({
			requestViaBackend,
			requestViaApp,
			onStarterRequested,
		});

		expect(outcome).toBe("app_fallback");
		expect(onStarterRequested).not.toHaveBeenCalled();
		expect(requestViaApp).toHaveBeenCalledTimes(1);
	});

	it("falls back to the desktop app prompt when the backend lacks the operation", async () => {
		const requestViaBackend = vi
			.fn()
			.mockRejectedValue(new Error("backend_expectation_mismatch"));
		const requestViaApp = vi.fn().mockResolvedValue(undefined);
		const onStarterRequested = vi.fn();

		const outcome = await requestSettingsLocalNetwork({
			requestViaBackend,
			requestViaApp,
			onStarterRequested,
		});

		expect(outcome).toBe("app_fallback");
		expect(onStarterRequested).not.toHaveBeenCalled();
		expect(requestViaApp).toHaveBeenCalledTimes(1);
	});
});
