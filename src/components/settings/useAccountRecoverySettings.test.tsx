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
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { RecoverySettingsSnapshot } from "@/lib/ipc/dureAccountRecovery";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { useAccountRecoverySettings } from "./useAccountRecoverySettings";
import { RecoveryRule } from "./AccountRecoverySettings";
import { servedLogin } from "@/test/loginUsageFixture";
import { parseLoginUsage } from "@/lib/usage/registeredLoginUsage";
import { setLang } from "@/lib/i18n";

function TestRule({ initialBackendId, provider = "codex" }: { initialBackendId?: string; provider?: "claude" | "codex" }) {
	const state = useAccountRecoverySettings({ backendId: initialBackendId, provider });
	return <RecoveryRule state={state} expanded />;
}

const mocks = vi.hoisted(() => ({
	get: vi.fn(),
	signIn: vi.fn(),
	put: vi.fn(),
	register: vi.fn(),
	profiles: vi.fn(),
	interfaceMode: "pro" as "basic" | "pro",
	state: {
		accounts: [
			{
				id: "personal",
				name: "Personal",
				provider: "codex",
				dir: "/fixture/accounts/codex-personal",
			},
		],
		agents: [] as unknown[],
		agentActivity: {} as Record<string, string>,
		sshHosts: [] as unknown[],
	},
}));
vi.mock("@/store", () => ({
	useStore: (selector: (state: typeof mocks.state) => unknown) =>
		selector(mocks.state),
}));
vi.mock("@/lib/ipc/dureAccountRecovery", () => ({
	createAccountRecoveryClient: (backendId: string) => ({
		get: (providerId: string, authority?: unknown, options?: unknown) =>
			mocks.get(backendId, providerId, authority, options),
		put: mocks.put,
	}),
}));
vi.mock("@/lib/agents/backendSignIn", async (original) => ({
	...(await original<typeof import("@/lib/agents/backendSignIn")>()),
	runBackendSignIn: mocks.signIn,
}));
vi.mock("@/lib/ipc/dureBackendProfiles", () => ({
	listDureBackendProfiles: mocks.profiles,
}));
vi.mock("@/lib/ipc/dureProviderCredentialProfile", () => ({
	registerDureProviderCredentialProfile: mocks.register,
}));
vi.mock("@/components/workspace/useInterfaceMode", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/components/workspace/useInterfaceMode")>()),
	useInterfaceMode: () => mocks.interfaceMode,
}));

function snapshot(
	backend = "local",
	providerId = "codex",
): RecoverySettingsSnapshot {
	return {
		providerId,
		policy: null,
		profiles: [],
		agentRan: null,
		ownConversations: null,
		logins: null,
		routeAuthority: testDureBackendRouteAuthority(
			backend,
			"generation-1",
			backend,
		),
	};
}
beforeEach(() => {
	setLang("en");
	vi.clearAllMocks();
	mocks.interfaceMode = "pro";
	mocks.signIn.mockReturnValue({ answer: vi.fn(), cancel: vi.fn() });
	mocks.state.agents = [];
	mocks.state.agentActivity = {};
	mocks.state.sshHosts = [];
	mocks.profiles.mockResolvedValue([
		{ id: "local", kind: "local", default: true },
		{ id: "team", kind: "ssh", default: false },
	]);
	mocks.get.mockImplementation(async (backend, provider) =>
		snapshot(backend, provider),
	);
	mocks.put.mockImplementation(async (request) => ({
		schemaVersion: 1,
		...request,
		revision: request.expectedRevision + 1,
		activatedAtMs: request.enabled ? 123 : null,
		updatedAtMs: 123,
	}));
	mocks.register.mockResolvedValue({
		kind: "credential_reference",
		reference_id: "personal",
		credential_generation: "generation-personal",
	});
});
afterEach(cleanup);

it("edits the viewed server's allowed account order without selecting or copying personal accounts", async () => {
	const authority = snapshot("team").routeAuthority;
	mocks.profiles.mockResolvedValue([
		{ id: "local", kind: "local", default: false },
		{ id: "team", kind: "ssh", default: true },
	]);
	// Registered under their folders' names, so they read "one" and "two".
	const profiles = ["codex-one", "codex-two"].map((referenceId) => ({
		schemaVersion: 1,
		providerId: "codex",
		referenceId,
		credentialGeneration: `generation-${referenceId}`,
	}));
	mocks.get.mockResolvedValue({ ...snapshot("team"), profiles });
	render(<TestRule />);
	fireEvent.click(await screen.findByRole("checkbox", { name: "one" }));
	fireEvent.click(screen.getByRole("checkbox", { name: "two" }));
	expect(mocks.get).toHaveBeenCalledOnce();
	fireEvent.click(screen.getByRole("button", { name: "Move two up" }));
	fireEvent.click(
		screen.getByRole("switch", { name: "Automatic account recovery · Beta" }),
	);
	fireEvent.click(screen.getByRole("button", { name: "Save" }));
	await waitFor(() => expect(mocks.put).toHaveBeenCalledOnce());
	expect(mocks.get).toHaveBeenCalledWith("team", "codex", undefined, {
		observeLogins: true,
	});
	expect(mocks.register).not.toHaveBeenCalled();
	expect(mocks.put.mock.calls[0][0]).toMatchObject({
		enabled: true,
		accounts: [{ profile: profiles[1] }, { profile: profiles[0] }],
		continueAfterReset: false,
	});
	expect(mocks.put.mock.calls[0][1]).toEqual(authority);
});

it("saves continuing after a reset on its own, without allowing any account", async () => {
	mocks.profiles.mockResolvedValueOnce([
		{ id: "local", kind: "local", default: false },
		{ id: "team", kind: "ssh", default: true },
	]);
	render(<TestRule />);
	// Codex's runtime reports its reset too, so its policy offers the switch.
	const reset = await screen.findByRole("switch", {
		name: "Continue when the limit resets",
	});
	await waitFor(() => expect(reset.hasAttribute("data-disabled")).toBe(false));
	fireEvent.click(reset);
	fireEvent.click(screen.getByRole("button", { name: "Save" }));
	await waitFor(() => expect(mocks.put).toHaveBeenCalledOnce());
	expect(mocks.get).toHaveBeenCalledWith("team", "codex", undefined, {
		observeLogins: true,
	});
	expect(mocks.put.mock.calls[0][0]).toMatchObject({
		providerId: "codex",
		enabled: false,
		accounts: [],
		continueAfterReset: true,
	});
	cleanup();
	const view = renderHook(useAccountRecoverySettings);
	await waitFor(() => expect(view.result.current.ready).toBe(true));
	view.rerender({provider:"claude"});
	await waitFor(() => expect(view.result.current.ready).toBe(true));
	act(() => view.result.current.setContinueAfterReset(true));
	await act(async () => view.result.current.save());
	expect(mocks.put.mock.calls[1][0]).toMatchObject({
		providerId: "claude",
		enabled: false,
		accounts: [],
		continueAfterReset: true,
	});
});

it("keeps the policy's recovery groups when it saves", async () => {
	const groups = [{ name: "Both jobs", accounts: ["work", "default"] }];
	mocks.get.mockImplementation(async (backend, provider) => ({
		...snapshot(backend, provider),
		policy: {
			schemaVersion: 1,
			providerId: provider,
			revision: 3,
			enabled: false,
			accounts: [],
			continueAfterReset: false,
			groups,
			activatedAtMs: null,
			updatedAtMs: 100,
		},
	}));
	const view = renderHook(useAccountRecoverySettings);
	await waitFor(() => expect(view.result.current.ready).toBe(true));
	act(() => view.result.current.setContinueAfterReset(true));
	await act(async () => view.result.current.save());
	expect(mocks.put.mock.calls[0][0]).toMatchObject({
		expectedRevision: 3,
		continueAfterReset: true,
		groups,
	});
});

it("shows going on with another provider once it is allowed, and takes it back on save", async () => {
	const goOnWith = [
		{
			profile: { schemaVersion: 1 as const, providerId: "claude", referenceId: "home", credentialGeneration: "generation-home" },
			name: "Home",
		},
	];
	mocks.get.mockImplementation(async (backend, provider) => ({ ...snapshot(backend, provider), goOnWith }));
	render(<TestRule />);
	const row = await screen.findByRole("switch", { name: "Go on with Claude Code" });
	expect(row.getAttribute("aria-checked")).toBe("true");
	expect(screen.getByText(/a chat agent moves to Claude Code and continues/)).toBeTruthy();
	// Dure tries it first and waits for the reset only when it can't.
	const reset = screen.getByRole("switch", { name: "Continue when the limit resets" });
	expect(row.compareDocumentPosition(reset) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
	// A save that leaves it alone doesn't name it: the backend keeps it.
	fireEvent.click(screen.getByRole("button", { name: "Save" }));
	await waitFor(() => expect(mocks.put).toHaveBeenCalledOnce());
	expect(mocks.put.mock.calls[0][0]).not.toHaveProperty("goOnWith");
	await waitFor(() => expect(row.hasAttribute("data-disabled")).toBe(false));
	fireEvent.click(row);
	fireEvent.click(screen.getByRole("button", { name: "Save" }));
	await waitFor(() => expect(mocks.put).toHaveBeenCalledTimes(2));
	expect(mocks.put.mock.calls[1][0]).toMatchObject({ goOnWith: [] });
	await waitFor(() => expect(screen.queryByRole("switch", { name: "Go on with Claude Code" })).toBeNull());
});

it.each([
	{ kinds: "terminal agents alone", chats: 0, says: /a terminal agent moves to Claude Code and continues/ },
	{ kinds: "both kinds", chats: 1, says: /chat and terminal agents move to Claude Code and continue/ },
])("names $kinds in the one row, and takes both back (#2857)", async ({ chats, says }) => {
	const home = {
		profile: { schemaVersion: 1 as const, providerId: "claude", referenceId: "home", credentialGeneration: "generation-home" },
		name: "Home",
	};
	mocks.get.mockImplementation(async (backend, provider) => ({
		...snapshot(backend, provider), goOnWith: Array(chats).fill(home), terminalsGoOnWith: [home],
	}));
	render(<TestRule />);
	const row = await screen.findByRole("switch", { name: "Go on with Claude Code" });
	expect(screen.getByText(says)).toBeTruthy();
	fireEvent.click(row);
	fireEvent.click(screen.getByRole("button", { name: "Save" }));
	await waitFor(() => expect(mocks.put).toHaveBeenCalledOnce());
	expect(mocks.put.mock.calls[0][0]).toMatchObject({ goOnWith: [], terminalsGoOnWith: [] });
	await waitFor(() => expect(screen.queryByRole("switch", { name: "Go on with Claude Code" })).toBeNull());
});

it("only offers personal accounts after explicit selection and save on the local server", async () => {
	const view = renderHook(useAccountRecoverySettings);
	await waitFor(() => expect(view.result.current.ready).toBe(true));
	expect(view.result.current.options).toEqual([
		{ id: "personal", name: "Personal" },
	]);
	expect(view.result.current.selected).toEqual([]);
	expect(mocks.register).not.toHaveBeenCalled();
	expect(mocks.put).not.toHaveBeenCalled();
	act(() => {
		view.result.current.setSelected(["personal"]);
		view.result.current.setEnabled(true);
	});
	expect(mocks.register).not.toHaveBeenCalled();
	await act(async () => view.result.current.save());
	expect(mocks.register).toHaveBeenCalledExactlyOnceWith(
		{
			providerId: "codex",
			referenceId: "personal",
			profileDirectoryName: "codex-personal",
		},
		{ profileId: "local", routeAuthority: snapshot().routeAuthority },
	);
	expect(mocks.put).toHaveBeenCalledWith(
		expect.objectContaining({
			providerId: "codex",
			expectedRevision: 0,
			enabled: true,
			accounts: [
				{
					profile: {
						schemaVersion: 1,
						providerId: "codex",
						referenceId: "personal",
						credentialGeneration: "generation-personal",
					},
					name: "Personal",
				},
			],
		}),
		snapshot().routeAuthority,
	);
});

it("joining a remote server neither lists nor copies personal credentials", async () => {
	const profile = {
		schemaVersion: 1 as const,
		providerId: "codex",
		referenceId: "shared",
		credentialGeneration: "server-generation",
	};
	mocks.get.mockImplementation(async (backend, provider) => ({
		...snapshot(backend, provider),
		profiles: backend === "team" ? [profile] : [],
	}));
	const view = renderHook(useAccountRecoverySettings);
	await waitFor(() => expect(view.result.current.ready).toBe(true));
	act(() => view.result.current.setBackendId("team"));
	await waitFor(() => expect(view.result.current.ready).toBe(true));
	// Nothing names this login: the screen shows it as unnamed.
	expect(view.result.current.options).toEqual([
		{ id: "shared", name: "shared", unnamed: true },
	]);
	expect(mocks.register).not.toHaveBeenCalled();
	act(() => {
		view.result.current.setSelected(["shared"]);
		view.result.current.setEnabled(true);
	});
	await act(async () => view.result.current.save());
	expect(mocks.register).not.toHaveBeenCalled();
	expect(mocks.put).toHaveBeenCalledWith(
		expect.objectContaining({ accounts: [{ profile, name: "shared" }] }),
		snapshot("team").routeAuthority,
	);
});

it("does not save an old server snapshot while the newly selected server is loading", async () => {
	let resolve!: (next: RecoverySettingsSnapshot) => void;
	mocks.get.mockImplementation((backend, provider) =>
		backend === "team"
			? new Promise<RecoverySettingsSnapshot>((finish) => {
					resolve = finish;
				})
			: Promise.resolve(snapshot(backend, provider)),
	);
	const view = renderHook(useAccountRecoverySettings);
	await waitFor(() => expect(view.result.current.ready).toBe(true));
	act(() => view.result.current.setBackendId("team"));
	expect(view.result.current.ready).toBe(false);
	await act(async () => view.result.current.save());
	expect(mocks.put).not.toHaveBeenCalled();
	await act(async () => resolve(snapshot("team")));
	expect(view.result.current.ready).toBe(true);
});

it("keeps a policy conflict visible without retrying the write", async () => {
	mocks.put.mockRejectedValueOnce(new Error("provider_recovery_conflict"));
	const view = renderHook(useAccountRecoverySettings);
	await waitFor(() => expect(view.result.current.ready).toBe(true));
	await act(async () => view.result.current.save());
	expect(view.result.current.error).toContain("provider_recovery_conflict");
	expect(mocks.put).toHaveBeenCalledOnce();
});

it("renders in Basic mode, displays observed usage and running agents, and honors deep-link props", async () => {
	mocks.interfaceMode = "basic";
	const nowSec = Math.floor(Date.now() / 1000);
	const resetMs = (nowSec + 7200) * 1000;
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
	mocks.state.agentActivity = { "agent-1": "working", "agent-2": "waiting" };
	mocks.state.agents = [
		{
			id: "agent-1",
			name: "Lead A",
			provider: "codex",
			projectId: "proj-1",
			worktreePath: "/srv/repo",
			branch: "main",
			sessionId: "agent-1",
			sessionKind: "ssh",
			executionProfile: {
				kind: "credential_reference",
				reference_id: "codex-one",
				credential_generation: "gen-one",
			},
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "team",
				interactionSessionId: "int-1",
			},
		},
		{
			id: "agent-2",
			name: "Lead B",
			provider: "codex",
			projectId: "proj-1",
			worktreePath: "/srv/repo",
			branch: "main",
			sessionId: "agent-2",
			sessionKind: "ssh",
			executionProfile: { kind: "provider_default" },
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "team",
				interactionSessionId: "int-2",
			},
		},
	];
	mocks.get.mockResolvedValue({
		...snapshot("team", "codex"),
		profiles: [p1, p2],
		names: new Map([
			["gen-one", "Primary"],
			["gen-two", "Backup"],
		]),
		logins: new Map([
			[
				"gen-one",
				{
					signedIn: true,
					usage: {
						capturedAtMs: nowSec * 1000,
						source: "check",
						fiveHour: { usedPercent: 40, resetsAtMs: resetMs },
						weekly: { usedPercent: 86, resetsAtMs: resetMs },
						modelWeekly: [],
						otherWindows: [],
						groupWindows: [],
						quotaGroups: [],
						separateLimits: [],
						resetWindows: [],
						credits: null,
						usageResetsAvailable: null,
						lastCheck: null,
					},
				},
			],
			["gen-two", { signedIn: false, usage: null }],
		]),
	});
	render(
		<TestRule initialBackendId="team" />,
	);
	expect(await screen.findByText("Primary")).toBeTruthy();
	expect(screen.getByText("86%")).toBeTruthy();
	expect(screen.getByText("Signed out")).toBeTruthy();
	expect(screen.getByText(/1 running · Lead A/)).toBeTruthy();
	expect(screen.getByText(/1 running on System login \(Lead B\)/)).toBeTruthy();

	fireEvent.click(screen.getByRole("button", { name: "Allow all" }));
	expect(
		(screen.getByRole("checkbox", { name: /Primary/ }) as HTMLInputElement).checked,
	).toBe(true);
	expect(
		(screen.getByRole("checkbox", { name: /Backup/ }) as HTMLInputElement).checked,
	).toBe(true);
});

it("adds an account and signs one in again on the viewed server, never on this computer (#2298)", async () => {
	const profiles = [{
		schemaVersion: 1 as const,
		providerId: "codex",
		referenceId: "codex-one",
		credentialGeneration: "generation-one",
	}];
	const logins = new Map([["generation-one", { signedIn: false, usage: null }]]);
	mocks.get.mockImplementation(async (backend, provider) => ({
		...snapshot(backend, provider), profiles, logins,
	}));
	const again = { name: "Sign in to “one” again…" };
	const view = render(<TestRule />);
	await screen.findByRole("checkbox", { name: "one" });
	expect(screen.queryByRole("button", again)).toBeNull();
	expect(screen.queryByRole("button", { name: "Add account" })).toBeNull();
	view.unmount();

	render(<TestRule initialBackendId="team" />);
	expect(await screen.findByRole("button", again)).toBeTruthy();
	fireEvent.click(screen.getByRole("button", { name: "Add account" }));
	expect((await screen.findByRole("dialog")).textContent).toContain(
		"Add a new Codex account on team",
	);
});

it("lists a finished sign-in and keeps the edits and policy it was changed from (#2298)", async () => {
	const profile = (name: string) => ({
		schemaVersion: 1 as const,
		providerId: "codex",
		referenceId: `codex-${name}`,
		credentialGeneration: `generation-${name}`,
	});
	const logins = (signedIn: boolean) =>
		new Map([["generation-one", { signedIn, usage: null }]]);
	mocks.get.mockResolvedValue({
		...snapshot("team"), profiles: [profile("one")], logins: logins(false),
	});
	const view = render(<TestRule initialBackendId="team" />);
	const box = (name: string) =>
		screen.findByRole("checkbox", { name }) as Promise<HTMLInputElement>;
	fireEvent.click(await box("one"));
	const again = { name: "Sign in to “one” again…" };
	fireEvent.click(screen.getByRole("button", again));
	expect(mocks.signIn.mock.calls[0][0]).toMatchObject({
		profileId: "team", directory: "codex-one", again: true,
	});
	// Another client changed the policy meanwhile.
	mocks.get.mockResolvedValue({
		...snapshot("team"),
		profiles: [profile("one"), profile("two")],
		logins: logins(true),
		policy: { revision: 7, enabled: true, continueAfterReset: false, accounts: [] } as never,
	});
	act(() => mocks.signIn.mock.calls[0][1]({ kind: "done", name: "one" }));
	fireEvent.click(await screen.findByRole("button", { name: "Done" }));
	expect((await box("two")).checked).toBe(false);
	expect((await box("one")).checked).toBe(true);
	expect(screen.queryByRole("button", again)).toBeNull();
	fireEvent.click(screen.getByRole("button", { name: "Save" }));
	await waitFor(() => expect(mocks.put).toHaveBeenCalledOnce());
	expect(mocks.put.mock.calls[0][0].expectedRevision).toBe(0);
	view.unmount();
});

it("drops a reload that answers after another server is shown (#2298)", async () => {
	const { result, rerender } = renderHook(
		({ backendId }) => useAccountRecoverySettings({ backendId }),
		{ initialProps: { backendId: "team" } },
	);
	await waitFor(() => expect(result.current.remote?.profileId).toBe("team"));
	let answer: (value: RecoverySettingsSnapshot) => void = () => {};
	mocks.get.mockReturnValueOnce(
		new Promise((resolve) => { answer = resolve; }),
	);
	const reloading = result.current.reloadAccounts();
	rerender({ backendId: "local" });
	await waitFor(() => expect(result.current.ready).toBe(true));
	await act(async () => {
		answer(snapshot("team"));
		await reloading;
	});
	expect(result.current.ready).toBe(true);
	expect(result.current.remote).toBeUndefined();
});

it.each(["success", "error"])("isolates a late save %s from the newly viewed provider", async (outcome) => {
	let finish!: () => void;
	mocks.put.mockImplementationOnce(
		() =>
			new Promise((resolve, reject) => {
				finish = () =>
					outcome === "error" ? reject(new Error("codex-only")) : resolve({ revision: 2, accounts: [], enabled: true });
			}),
	);
	const view = renderHook(
		({ provider }) => useAccountRecoverySettings({ backendId: "local", provider, providers: ["claude", "codex"] }),
		{
			initialProps: { provider: "codex" as "codex" | "claude" },
		},
	);
	await waitFor(() => expect(view.result.current.ready).toBe(true));
	let saved!: Promise<void>;
	act(() => {
		saved = view.result.current.save();
	});
	view.rerender({ provider: "claude" });
	await waitFor(() => expect(view.result.current.ready).toBe(true));
	expect(view.result.current.provider).toBe("claude");
	await act(async () => {
		finish();
		await saved;
	});
	expect(view.result.current.error).toBeUndefined();
	expect(view.result.current.ready).toBe(true);
	expect(view.result.current.snapshot?.providerId).toBe("claude");
	view.rerender({ provider: "codex" });
	await waitFor(() => expect(view.result.current.ready).toBe(true));
	if (outcome === "error") expect(view.result.current.error).toContain("codex-only");
	else expect(view.result.current.snapshot?.policy?.revision).toBe(2);
});

it("counts one chosen account and explains that excluded accounts stay put", async () => {
	const profiles = ["codex-one", "codex-two"].map((referenceId) => ({
		providerId: "codex",
		referenceId,
		schemaVersion: 1,
		credentialGeneration: referenceId,
	}));
	mocks.get.mockResolvedValue({ ...snapshot("local"), profiles });
	render(<TestRule />);
	fireEvent.click(await screen.findByRole("checkbox", { name: "one" }));
	fireEvent.click(screen.getByRole("switch", { name: /Automatic account recovery/ }));
	expect(screen.getByText(/1 chosen account$/)).toBeTruthy();
	expect(screen.getByText(/an account you leave out stays on that account/i)).toBeTruthy();
});

it("keeps a resting server account’s current window and explains when it was last checked", async () => {
	const now = Date.now() / 1000;
	const usage = parseLoginUsage(servedLogin("one", {
		capturedAt: now - 120,
		fiveHour: { usedPercent: 36, resetsAt: now + 600 },
		lastCheck: { checkedAt: now - 60, error: "claude_usage_login_expired" },
	}).usage);
	mocks.get.mockResolvedValue({
		...snapshot("team", "claude"),
		profiles: [{ schemaVersion: 1, providerId: "claude", referenceId: "claude-one", credentialGeneration: "generation-one" }],
		logins: new Map([["generation-one", { signedIn: true, usage }]]),
	});
	render(<TestRule initialBackendId="team" provider="claude" />);
	expect(await screen.findByText("36%")).toBeTruthy();
	const note = screen.getByText(/Not checked since/);
	expect(note.classList.contains("text-muted-foreground")).toBe(true);
	expect(screen.queryByRole("button", { name: "Sign in to “one” again…" })).toBeNull();
	fireEvent.pointerMove(note, { pointerType: "mouse" });
	expect((await screen.findByRole("tooltip")).textContent).toContain("Claude Code renew this login");
	expect(mocks.signIn).not.toHaveBeenCalled();
});
