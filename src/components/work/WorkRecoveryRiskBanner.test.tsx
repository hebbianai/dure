// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setLang } from "@/lib/i18n";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { RecoverySettingsSnapshot } from "@/lib/ipc/dureAccountRecovery";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import type { RegisteredLoginUsage } from "@/lib/usage/registeredLoginUsage";

const mocks = vi.hoisted(() => ({
	get: vi.fn(),
	move: vi.fn(),
	put: vi.fn(),
	profiles: vi.fn(),
	openSettingsPage: vi.fn(),
}));

vi.mock("@/lib/ipc/dureAccountRecovery", () => ({
	createAccountRecoveryClient: (backendId: string) => ({
		move: mocks.move,
		get: (providerId: string, authority?: unknown, options?: unknown) =>
			mocks.get(backendId, providerId, authority, options),
		put: (body: unknown, authority: unknown) =>
			mocks.put(backendId, body, authority),
	}),
}));
vi.mock("@/lib/ipc/dureBackendProfiles", () => ({
	listDureBackendProfiles: mocks.profiles,
}));
vi.mock("@/lib/settings/settingsBus", () => ({
	openSettingsPage: mocks.openSettingsPage,
}));
vi.mock("@/components/usage/useRecentUsage", () => ({
	useRecentUsage: () => ({ u5: null }),
}));

import { WorkRecoveryRiskBanner } from "./WorkRecoveryRiskBanner";

const initial = useStore.getState();

function usage(pctWeekly: number): RegisteredLoginUsage {
	const nowSec = Math.floor(Date.now() / 1000);
	return {
		capturedAtMs: nowSec * 1000,
		source: "check",
		fiveHour: { usedPercent: 20, resetsAtMs: (nowSec + 3600) * 1000 },
		weekly: { usedPercent: pctWeekly, resetsAtMs: (nowSec + 7200) * 1000 },
		modelWeekly: [],
		otherWindows: [],
		groupWindows: [],
		quotaGroups: [],
		separateLimits: [],
		resetWindows: [],
		credits: null,
		usageResetsAvailable: null,
		lastCheck: null,
	};
}

const p1 = {
	schemaVersion: 1 as const,
	providerId: "codex",
	referenceId: "codex-one",
	credentialGeneration: "gen-one",
};
const p2 = {
	schemaVersion: 1 as const,
	providerId: "codex",
	referenceId: "codex-two",
	credentialGeneration: "gen-two",
};

function seedRemoteAgents() {
	useStore.setState({
		agentActivity: {
			"agent-1": "working",
			"agent-2": "waiting",
			"agent-3": "working",
		},
		sshHosts: [
			{
				id: "host-work",
				name: "Work server",
				host: "work.example.test",
				port: 22,
				user: "dev",
				auth: "auto",
			},
		],
		agents: ["Lead A", "Lead B", "Lead C"].map((name, index) =>
			agentFixture({
				id: `agent-${index + 1}`,
				name,
				provider: "codex",
				executionProfile: {
					kind: "credential_reference",
					reference_id: "codex-one",
					credential_generation: "gen-one",
				},
				interactionProfile: {
					schemaVersion: 1,
					kind: "structured_protocol",
					backendProfileId: "work-server",
					interactionSessionId: `int-${index + 1}`,
				},
			}),
		),
	});
}

beforeEach(() => {
	setLang("en");
	vi.clearAllMocks();
	useStore.setState(initial, true);
	mocks.profiles.mockResolvedValue([
		{
			id: "work-server",
			kind: "ssh",
			default: false,
			target: {
				source: "ssh",
				hostId: "work-server",
				appHostId: "host-work",
				remote: { host: "work.example.test", port: 22, user: "dev" },
			},
			missingCapabilities: [],
			protocolSupported: true,
		},
	]);
});

afterEach(() => {
	useAgentAttention.setState({ limitMoves: [] });
	cleanup();
	useStore.setState(initial, true);
});

describe("WorkRecoveryRiskBanner", () => {
	it("stays silent and skips backend reads when no live agents run", () => {
		useStore.setState({ agents: [] });
		const { container } = render(<WorkRecoveryRiskBanner />);
		expect(container.firstChild).toBeNull();
		expect(mocks.get).not.toHaveBeenCalled();
	});

	it("shows one grouped risk banner and enables recovery in one click when one backup exists", async () => {
		seedRemoteAgents();
		const authority = testDureBackendRouteAuthority(
			"work-server",
			"gen-1",
			"work-server",
		);
		const snap: RecoverySettingsSnapshot = {
			providerId: "codex",
			policy: null,
			profiles: [p1, p2],
			agentRan: null,
			ownConversations: null,
			names: new Map([
				["gen-one", "Primary"],
				["gen-two", "Backup"],
			]),
			logins: new Map([
				["gen-one", { signedIn: true, usage: usage(88) }],
				["gen-two", { signedIn: true, usage: usage(12) }],
			]),
			routeAuthority: authority,
		};
		mocks.get.mockResolvedValue(snap);
		mocks.put.mockImplementation(async (_backend, body) => ({
			schemaVersion: 1,
			...(body as Record<string, unknown>),
			revision: 1,
			activatedAtMs: 100,
			updatedAtMs: 100,
		}));

		render(<WorkRecoveryRiskBanner />);
		expect(
			await screen.findByText(/Work server · Codex \(Primary\) Weekly limit at 88%/),
		).toBeTruthy();
		expect(screen.getByText(/3 running \(Lead A, Lead B, Lead C\)/)).toBeTruthy();

		// Clicking Configure jumps directly to Accounts with that server + provider.
		fireEvent.click(screen.getByRole("button", { name: "Configure…" }));
		expect(mocks.openSettingsPage).toHaveBeenCalledExactlyOnceWith("accounts", {
			server: "work-server",
			provider: "codex",
		});

		// Clicking 1-click button enables automatic recovery on the exact route authority.
		mocks.get.mockResolvedValue({
			...snap,
			policy: {
				schemaVersion: 1,
				providerId: "codex",
				revision: 1,
				enabled: true,
				accounts: [
					{ profile: p1, name: "Primary" },
					{ profile: p2, name: "Backup" },
				],
				continueAfterReset: false,
				groups: [],
				activatedAtMs: 100,
				updatedAtMs: 100,
			},
		});
		fireEvent.click(
			screen.getByRole("button", { name: "Allow Backup & turn on" }),
		);
		await waitFor(() => expect(mocks.put).toHaveBeenCalledOnce());
		expect(mocks.put.mock.calls[0][0]).toBe("work-server");
		expect(mocks.put.mock.calls[0][1]).toMatchObject({
			providerId: "codex",
			expectedRevision: 0,
			enabled: true,
			accounts: [
				{ profile: p1, name: "Primary" },
				{ profile: p2, name: "Backup" },
			],
		});
		expect(mocks.put.mock.calls[0][2]).toEqual(authority);
		await waitFor(() =>
			expect(
				document.querySelector('[data-slot="work-recovery-risk-banner"]'),
			).toBeNull(),
		);
	});

	it("allows dismissing the banner quietly", async () => {
		seedRemoteAgents();
		const authority = testDureBackendRouteAuthority(
			"work-server",
			"gen-1",
			"work-server",
		);
		mocks.get.mockResolvedValue({
			providerId: "codex",
			policy: null,
			profiles: [p1, p2],
			agentRan: null,
			ownConversations: null,
			names: new Map([
				["gen-one", "Primary"],
				["gen-two", "Backup"],
			]),
			logins: new Map([
				["gen-one", { signedIn: true, usage: usage(91) }],
				["gen-two", { signedIn: true, usage: usage(15) }],
			]),
			routeAuthority: authority,
		});

		render(<WorkRecoveryRiskBanner />);
		await screen.findByText(/Work server · Codex/);
		fireEvent.click(screen.getByRole("button", { name: "Close" }));
		expect(
			document.querySelector('[data-slot="work-recovery-risk-banner"]'),
		).toBeNull();
	});
});

it("confirms the current group only and keeps the partial result after refresh", async () => {
	const offer = {
		id: "a".repeat(32), profileId: "team", target: "Home",
		authority: testDureBackendRouteAuthority("team", "process-1", "team"),
		limit: { count: 5, account: "Work", window: "weekly" as const, resetsAtMs: Date.now() + 60000 },
	};
	useAgentAttention.setState({ limitMoves: [offer] });
	mocks.move.mockImplementation(async () => {
		useAgentAttention.setState({ limitMoves: [] });
		return { moved: 3, skipped: 2, reason: "busy", retryOfferId: "c".repeat(32) };
	});
	render(<WorkRecoveryRiskBanner />);
	expect(screen.getByText("5 agents stopped")).toBeTruthy();
	fireEvent.click(screen.getByText("Move them to Home"));
	expect(mocks.move).not.toHaveBeenCalled();
	expect(screen.getByText(/restart on Home and keep their conversations/)).toBeTruthy();
	fireEvent.click(screen.getByText("Move"));
	const message = "Moved 3 to Home. 2 were busy and didn't move.";
	await screen.findByText(`${message} Try again in a moment.`);
	expect(mocks.move).toHaveBeenCalledWith(offer);
	const remaining = { ...offer, id: "c".repeat(32), limit: { ...offer.limit, count: 2 } };
	act(() => useAgentAttention.setState({ limitMoves: [
		{ ...remaining, id: "d".repeat(32) },
		{ ...remaining, authority: testDureBackendRouteAuthority("team", "process-2", "team") },
	] }));
	expect(screen.queryByText("Move the other 2 to Home")).toBeNull();
	act(() => useAgentAttention.setState({ limitMoves: [remaining] }));
	expect(screen.getByText(message)).toBeTruthy();
	fireEvent.click(screen.getByText("Move the other 2 to Home"));
	expect(mocks.move).toHaveBeenCalledTimes(1);
	expect(screen.queryByRole("button", { name: "Close" })).toBeNull();
	fireEvent.click(screen.getByText("Cancel"));
	expect(screen.getByText("Move the other 2 to Home")).toBeTruthy();
});

it("names a single stopped agent and allows cancelling without moving", () => {
	useAgentAttention.setState({ limitMoves: [{
		name: "Scout", id: "b".repeat(32), profileId: "team", target: "Home",
		authority: testDureBackendRouteAuthority("team", "process-1", "team"),
		limit: { count: 1, account: "Work", window: "weekly", resetsAtMs: Date.now() + 60000 },
	}] });
	render(<WorkRecoveryRiskBanner />);
	expect(screen.getByText("Scout")).toBeTruthy();
	fireEvent.click(screen.getByText("Move it to Home"));
	expect(screen.getByText("It'll restart on Home and keep its conversation.")).toBeTruthy();
	fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
	expect(screen.getByText("Move it to Home")).toBeTruthy();
	expect(mocks.move).not.toHaveBeenCalled();
});
