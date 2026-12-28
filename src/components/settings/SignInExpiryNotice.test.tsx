// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SignInExpiryNotice } from "@/components/settings/SignInExpiryNotice";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import { SIGN_IN_EXPIRY_NOTICE_STORAGE_KEY } from "@/lib/usage/signInExpiryNotice";
import { useSignInExpiryNotice } from "@/lib/usage/useSignInExpiryNotice";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { useStore } from "@/store";

const mocks = vi.hoisted(() => ({
	get: vi.fn(),
	openSettingsPage: vi.fn(),
}));

vi.mock("@/lib/ipc/dureAccountRecovery", () => ({
	createAccountRecoveryClient: (profileId: string) => ({
		get: (provider: string, authority?: unknown, options?: unknown) =>
			mocks.get(profileId, provider, authority, options),
	}),
}));

// The store publishes each durable commit through Tauri's emit. With no bridge
// in a test, every emit polls for it every 25 ms, so a simulated day of fake
// time ran millions of timers and the 24-hour steps timed out.
vi.mock("@tauri-apps/api/event", () => ({
	emit: vi.fn(async () => {}),
	listen: vi.fn(async () => () => {}),
}));

vi.mock("@/lib/settings/settingsBus", () => ({
	openSettingsPage: (...args: unknown[]) => mocks.openSettingsPage(...args),
}));

const DAY_MS = 24 * 60 * 60 * 1000;

function Harness({ hidden = false }: { hidden?: boolean }) {
	const notice = useSignInExpiryNotice(true);
	return <SignInExpiryNotice notice={notice} hidden={hidden} />;
}

beforeEach(async () => {
	await ensureLangLoaded("en");
	setLang("en");
	localStorage.removeItem(SIGN_IN_EXPIRY_NOTICE_STORAGE_KEY);
	mocks.get.mockReset();
	mocks.openSettingsPage.mockReset();
	useStore.setState({
		accounts: [
			{ id: "claude-work", provider: "claude", name: "work", dir: "/tmp/claude-work" },
			{ id: "claude-personal", provider: "claude", name: "personal", dir: "/tmp/claude-personal" },
			{ id: "claude-fresh", provider: "claude", name: "fresh", dir: "/tmp/claude-fresh" },
		],
		agents: [],
		sshHosts: [],
	});
});

afterEach(() => {
	cleanup();
	localStorage.removeItem(SIGN_IN_EXPIRY_NOTICE_STORAGE_KEY);
	useStore.setState({ accounts: [], agents: [], sshHosts: [] });
});

describe("SignInExpiryNotice", () => {
	it("bundles every login ending in the next week once one is within 3 days, opens Settings on Sign in again, and never repeats for the same sign-in", async () => {
		const now = Date.now();
		mocks.get.mockResolvedValue({
			routeAuthority: testDureBackendRouteAuthority("local", "gen-1"),
			profiles: [
				{ providerId: "claude", referenceId: "claude-work", credentialGeneration: "gen-work" },
				{ providerId: "claude", referenceId: "claude-personal", credentialGeneration: "gen-personal" },
				{ providerId: "claude", referenceId: "claude-fresh", credentialGeneration: "gen-fresh" },
			],
			policy: { providerId: "claude", revision: 1, enabled: false, accounts: [] },
			names: new Map([
				["gen-work", "work"],
				["gen-personal", "personal"],
				["gen-fresh", "fresh"],
			]),
			logins: new Map([
				["gen-work", { signedIn: true, loginExpiresAtMs: now + DAY_MS, usage: null }],
				["gen-personal", { signedIn: true, loginExpiresAtMs: now + 5 * DAY_MS, usage: null }],
				["gen-fresh", { signedIn: true, loginExpiresAtMs: now + 14 * DAY_MS, usage: null }],
			]),
		});

		const { unmount } = render(<Harness />);
		await waitFor(() => {
			expect(screen.getByText("2 Claude Code sign-ins ending soon")).toBeTruthy();
		});
		expect(screen.getByText("work")).toBeTruthy();
		expect(screen.getByText("personal")).toBeTruthy();
		expect(screen.getByText("tomorrow")).toBeTruthy();
		expect(screen.queryByText("fresh")).toBeNull();

		fireEvent.click(screen.getByRole("button", { name: "Sign in again" }));
		expect(mocks.openSettingsPage).toHaveBeenCalledWith("accounts", {
			server: "local",
			provider: "claude",
		});
		expect(screen.queryByText("2 Claude Code sign-ins ending soon")).toBeNull();

		// Remounting for the same sign-ins does not announce again.
		unmount();
		render(<Harness />);
		await waitFor(() => expect(mocks.get).toHaveBeenCalledTimes(2));
		expect(screen.queryByText("2 Claude Code sign-ins ending soon")).toBeNull();
	});

	it("dismisses on Not now and stays hidden for the same sign-in", async () => {
		const now = Date.now();
		mocks.get.mockResolvedValue({
			routeAuthority: testDureBackendRouteAuthority("local", "gen-1"),
			profiles: [
				{ providerId: "claude", referenceId: "claude-work", credentialGeneration: "gen-work" },
			],
			policy: { providerId: "claude", revision: 1, enabled: false, accounts: [] },
			names: new Map([["gen-work", "work"]]),
			logins: new Map([
				["gen-work", { signedIn: true, loginExpiresAtMs: now + 2 * DAY_MS, usage: null }],
			]),
		});

		render(<Harness />);
		await waitFor(() => {
			expect(screen.getByText("Claude Code sign-in ending soon")).toBeTruthy();
		});
		fireEvent.click(screen.getByRole("button", { name: "Close" }));
		expect(screen.queryByText("Claude Code sign-in ending soon")).toBeNull();
		expect(mocks.openSettingsPage).not.toHaveBeenCalled();
	});

	it("names remote servers via backendProfileDisplayName, opens that server when sole computer, and re-arms across 24h timer steps", async () => {
		vi.useFakeTimers();
		try {
			const baseNow = Date.UTC(2026, 11, 28, 12, 0, 0);
			vi.setSystemTime(baseNow);
			useStore.setState({
				accounts: [],
				agents: [
					{
						id: "agent-remote",
						name: "remote-worker",
						provider: "claude",
						sessionId: "sess-1",
						projectId: "proj-1",
						runtimeBinding: {
							runtime: "hmux_managed_v1",
							source: "ssh",
							backendProfileId: "box-1",
							hostId: "host-box",
						},
					} as unknown as ReturnType<typeof useStore.getState>["agents"][number],
				],
				sshHosts: [
					{
						id: "host-box",
						name: "Build Box",
						host: "box.example",
						user: "dev",
						port: 22,
						auth: "auto",
					},
				],
			});
			mocks.get.mockImplementation(async (profileId: string) => {
				if (profileId === "box-1") {
					return {
						routeAuthority: {
							...testDureBackendRouteAuthority("box-1", "gen-remote", "box-1"),
							target: {
								source: "ssh" as const,
								hostId: "box-1",
								appHostId: "host-box",
								remote: {
									host: "box.example",
									user: "dev",
									port: 22,
								},
							},
						},
						profiles: [
							{ providerId: "claude", referenceId: "claude-ci", credentialGeneration: "gen-ci" },
						],
						policy: {
							schemaVersion: 1,
							providerId: "claude",
							revision: 1,
							enabled: false,
							accounts: [],
							continueAfterReset: false,
							groups: [],
							activatedAtMs: null,
							updatedAtMs: 0,
						},
						names: new Map([["gen-ci", "ci-runner"]]),
						logins: new Map([
							["gen-ci", { signedIn: true, loginExpiresAtMs: baseNow + 5 * DAY_MS, usage: null }],
						]),
					};
				}
				return {
					routeAuthority: testDureBackendRouteAuthority("local", "gen-local"),
					profiles: [],
					policy: {
						schemaVersion: 1,
						providerId: "claude",
						revision: 1,
						enabled: false,
						accounts: [],
						continueAfterReset: false,
						groups: [],
						activatedAtMs: null,
						updatedAtMs: 0,
					},
					names: new Map(),
					logins: new Map(),
				};
			});

			render(<Harness />);
			// Flush initial backend reads and effect scheduling.
			await act(async () => {
				await vi.advanceTimersByTimeAsync(10);
			});
			// 5 days away: not yet within 3-day trigger window.
			expect(screen.queryByText("Claude Code sign-in ending soon")).toBeNull();

			// Step 1 (24h clamp): still 4 days away, timer must re-arm.
			await act(async () => {
				await vi.advanceTimersByTimeAsync(DAY_MS);
			});
			expect(screen.queryByText("Claude Code sign-in ending soon")).toBeNull();

			// Step 2 (48h total): crosses into 3-day trigger window and displays SSH host name.
			await act(async () => {
				await vi.advanceTimersByTimeAsync(DAY_MS);
			});
			expect(screen.getByText("Claude Code sign-in ending soon")).toBeTruthy();
			expect(screen.getByText("ci-runner · Build Box")).toBeTruthy();
			// All named logins live on box-1 -> Sign in again opens box-1 directly.
			fireEvent.click(screen.getByRole("button", { name: "Sign in again" }));
			expect(mocks.openSettingsPage).toHaveBeenCalledWith("accounts", {
				server: "box-1",
				provider: "claude",
			});
		} finally {
			vi.useRealTimers();
		}
	});
});
