// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	renderHook,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAccountRecoverySettings } from "@/components/settings/useAccountRecoverySettings";
import { type BackendRecoveryReport, mergeRecoveryWaits } from "@/lib/agents/agentRecoveryWaitRuntime";
import { publishRecoverySettings, refreshBackendLogins } from "@/lib/agents/backendLoginRegistry";
import { clockTimeLabel } from "@/lib/ui/clockTime";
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

function oneLogin(enabled = true, pct = 100, reset: number | null = Date.now() + 3600000): RecoverySettingsSnapshot {
	return {
		providerId: "codex",
		policy: {
			schemaVersion: 1, providerId: "codex", revision: 1, enabled,
			accounts: [{ profile: p1, name: "Primary" }], continueAfterReset: true,
			groups: [], activatedAtMs: 100, updatedAtMs: 100,
		},
		profiles: [p1],
		agentRan: null,
		ownConversations: null,
		names: new Map([["gen-one", "Primary"]]),
		logins: new Map([["gen-one", {
			signedIn: true, usage: { ...usage(20), fiveHour: { usedPercent: pct, resetsAtMs: reset } },
		}]]),
		routeAuthority: testDureBackendRouteAuthority("work-server", "gen-1", "work-server"),
	};
}

function report(...times: number[]): BackendRecoveryReport {
	return {
		covers: new Map(["agent-1", "agent-2", "agent-3"].map((id) => [id, "codex-one"])),
		failures: 0,
		lists: {
			waits: times.map((resumeAtMs, i) => ({
				agentId: `agent-${i + 1}`, attemptId: `attempt-${i}`, resumeAtMs,
			})),
			signedOutSwitches: [],
		},
	};
}

function publish(server: BackendRecoveryReport, other?: BackendRecoveryReport) {
	const reports = new Map([["work-server", server]]);
	if (other) reports.set("other", other);
	useAgentAttention.getState().setRecoveryFacts(mergeRecoveryWaits(useStore.getState(), reports));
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
	cleanup();
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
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

	it("shows only the planned continuation on a full five-hour login and follows a retry", async () => {
		seedRemoteAgents();
		const at = Date.now() + 3900000;
		publish(report(at));
		mocks.get.mockResolvedValue(oneLogin());
		render(<WorkRecoveryRiskBanner />);
		const line = await screen.findByText(/1 agent will continue/);
		expect(line.textContent).toContain(clockTimeLabel(at, "en"));
		expect(line.textContent).not.toContain("Lead");
		expect(document.querySelector("svg, button")).toBeNull();
		expect(screen.queryByText(/without automatic recovery/)).toBeNull();
		act(() => publish(report()));
		expect(screen.queryByText(/will continue/)).toBeNull();
		expect(mocks.get).toHaveBeenCalledOnce();
	});

	it("separates stopped agents from plans at different times even without a reset reading", async () => {
		seedRemoteAgents();
		const first = Date.now() + 4200000;
		publish(report(first + 600000, first));
		useAgentAttention.setState({ displayStates: { "agent-3": "limit" } });
		mocks.get.mockResolvedValue(oneLogin(true, 100, null));
		render(<WorkRecoveryRiskBanner />);
		const line = await screen.findByText(/2 agents will continue/);
		expect(line.textContent).toContain(`starting at ${clockTimeLabel(first, "en")}`);
		const warning = screen.getByText(/1 agent stopped at the limit/);
		expect(warning.textContent).toContain("Lead C");
		expect(warning.textContent).not.toMatch(/Lead [AB]/);
		expect(screen.queryByText(/Configure|without automatic recovery/)).toBeNull();
		act(() => useStore.setState(({ agents }) => ({ agents: agents.slice(0, 2) })));
		expect(screen.queryByText(/stopped/)).toBeNull();
		expect(screen.getByText(/2 agents will continue/)).toBeTruthy();
	});

	it.each(["off", "unlisted"])("keeps the configuration warning for %s recovery", async (reason) => {
		seedRemoteAgents();
		const snapshot = oneLogin(reason !== "off");
		if (reason === "unlisted") snapshot.policy = { ...snapshot.policy!, accounts: [{ profile: p2, name: "Backup" }] };
		mocks.get.mockResolvedValue(snapshot);
		render(<WorkRecoveryRiskBanner />);
		expect(await screen.findByText(/without automatic recovery/)).toBeTruthy();
		expect(screen.getByRole("button", { name: "Configure…" })).toBeTruthy();
	});

	it("follows a save from Settings while Work stays open", async () => {
		seedRemoteAgents();
		publish(report(Date.now() + 3900000));
		mocks.get.mockResolvedValue(oneLogin(false));
		mocks.put.mockResolvedValue({ ...oneLogin().policy, revision: 2 });
		render(<WorkRecoveryRiskBanner />);
		const settings = renderHook(() => useAccountRecoverySettings({ backendId: "work-server" }));
		await waitFor(() => expect(settings.result.current.ready).toBe(true));
		expect(await screen.findByText(/without automatic recovery/)).toBeTruthy();
		act(() => settings.result.current.setEnabled(true));
		await act(() => settings.result.current.save());
		expect(screen.queryByText(/Configure|without automatic recovery/)).toBeNull();
		expect(await screen.findByText(/1 agent will continue/)).toBeTruthy();
	});

	it("does not hide a new plan when the old configuration warning was dismissed", async () => {
		seedRemoteAgents();
		publish(report(Date.now() + 3900000));
		const before = oneLogin(false);
		mocks.get.mockResolvedValue(before);
		await act(async () => { render(<WorkRecoveryRiskBanner />); });
		fireEvent.click(screen.getByRole("button", { name: "Close" }));
		act(() => publishRecoverySettings("codex", before, { ...before, policy: oneLogin().policy }));
		expect(screen.getByText(/1 agent will continue/)).toBeTruthy();
	});

	it("drops the usage notice when the window resets without waiting for another policy read", async () => {
		vi.useFakeTimers();
		try {
			seedRemoteAgents();
			publish(report());
			mocks.get.mockResolvedValue(oneLogin(true, 88, Date.now() + 5000));
			await act(async () => { render(<WorkRecoveryRiskBanner />); });
			expect(screen.getByText(/No other account/)).toBeTruthy();
			await act(async () => { await vi.advanceTimersByTimeAsync(31000); });
			expect(screen.queryByRole("status")).toBeNull();
			expect(mocks.get).toHaveBeenCalledOnce();
		} finally {
			cleanup();
			vi.useRealTimers();
		}
	});

	it("keeps a newer Settings save when an earlier usage check finishes", async () => {
		seedRemoteAgents();
		publish(report(Date.now() + 3900000));
		const before = oneLogin(false);
		mocks.get.mockResolvedValue(before);
		await act(async () => { render(<WorkRecoveryRiskBanner />); });
		let finish!: (snapshot: RecoverySettingsSnapshot) => void;
		mocks.get.mockReturnValueOnce(new Promise<RecoverySettingsSnapshot>((resolve) => { finish = resolve; }));
		let refresh!: Promise<void>;
		act(() => { refresh = refreshBackendLogins("work-server", "codex"); });
		act(() => publishRecoverySettings("codex", before, { ...before, policy: { ...before.policy!, enabled: true, revision: 2 } }));
		await act(async () => {
			finish(before);
			await refresh;
		});
		expect(screen.getByText(/1 agent will continue/)).toBeTruthy();
		expect(screen.queryByText(/Configure/)).toBeNull();
	});

	it("reports the lack of a spare and describes the setting before any stop", async () => {
		seedRemoteAgents();
		publish(report());
		mocks.get.mockResolvedValue(oneLogin(true, 84));
		render(<WorkRecoveryRiskBanner />);
		expect(await screen.findByText(/No other account/)).toBeTruthy();
		expect(screen.getByText(/set to retry once after the limit resets/)).toBeTruthy();
		expect(screen.queryByText(/will continue|Configure|Lead/)).toBeNull();
	});

	it("does not promise a retry when the provider gave no reset time", async () => {
		seedRemoteAgents();
		publish(report());
		const snapshot = oneLogin(true, 83, null);
		mocks.get.mockResolvedValue(snapshot);
		render(<WorkRecoveryRiskBanner />);
		expect(await screen.findByText(/No other account/)).toBeTruthy();
		expect(screen.queryByText(/retry|continue|Configure/)).toBeNull();
	});

	it("follows a manual account move without counting agents still working", async () => {
		seedRemoteAgents();
		publish(report());
		useAgentAttention.setState({ displayStates: { "agent-1": "limit" } });
		const snapshot = oneLogin();
		snapshot.policy = { ...snapshot.policy!, continueAfterReset: false };
		mocks.get.mockResolvedValue(snapshot);
		render(<WorkRecoveryRiskBanner />);
		expect(await screen.findByText(/1 agent stopped at the limit/)).toBeTruthy();
		act(() => useStore.setState(({ agents }) => ({
			agents: agents.map((agent) => agent.id !== "agent-1" ? agent : {
				...agent, executionProfile: { kind: "provider_default" as const },
			}),
		})));
		expect(screen.queryByText(/stopped|retry|continue|Configure/)).toBeNull();
	});

	it("never assigns another server's plan to an agent with the same ID", async () => {
		seedRemoteAgents();
		const [agent] = useStore.getState().agents;
		useStore.setState({ agents: [agent, {
			...agent, interactionProfile: { ...agent.interactionProfile!, backendProfileId: "other" },
		}] });
		const at = Date.now() + 3900000;
		publish(report(at), report(at + 600000));
		mocks.get.mockImplementation(async (server) => server === "work-server" ? oneLogin() : oneLogin(true, 10));
		render(<WorkRecoveryRiskBanner />);
		expect((await screen.findByText(/1 agent will continue/)).textContent).toContain(clockTimeLabel(at, "en"));
		act(() => publish(report(), report(at)));
		expect(screen.queryByText(/will continue/)).toBeNull();
	});

	it.each(["unreachable", "legacy"])("makes no claims when the server is %s", async (kind) => {
		seedRemoteAgents();
		useAgentAttention.setState({ displayStates: { "agent-2": "limit" } });
		publish(kind === "unreachable"
			? { ...report(Date.now() + 3900000), failures: 1 }
			: { covers: new Map(), failures: 4 });
		mocks.get.mockResolvedValue(oneLogin());
		await act(async () => { render(<WorkRecoveryRiskBanner />); });
		expect(screen.queryByRole("status")).toBeNull();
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
