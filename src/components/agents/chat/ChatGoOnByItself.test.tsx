// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
	ChatGoOnByItself,
	ChatLoginContext,
	GoOnByItself,
} from "@/components/agents/chat/ChatGoOnByItself";
import type {
	RecoveryAccount,
	RecoveryPolicy,
} from "@/lib/agents/accountRecoveryContract";
import {
	knownBackendLogins,
	publishRecoverySettings,
} from "@/lib/agents/backendLoginRegistry";
import type {
	AgentAccountMoveNoticeV1,
	AgentInteractionBindingV1,
} from "@/lib/agents/chat/agentConversationTypes";
import { t } from "@/lib/i18n";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const mocks = vi.hoisted(() => ({ get: vi.fn(), put: vi.fn(), missing: [] as string[] }));
vi.mock("@/lib/ipc/dureBackendProfiles", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureBackendProfiles")>()),
	listDureBackendProfilesIfAny: async () => [
		{ id: `backend-${backend}`, protocolSupported: true, missingCapabilities: mocks.missing },
	],
}));
vi.mock("@/lib/ipc/dureAccountRecovery", () => ({
	createAccountRecoveryClient: () => ({ get: mocks.get, put: mocks.put }),
}));

const codex: RecoveryAccount = {
	profile: {
		schemaVersion: 1,
		providerId: "codex",
		referenceId: "codex-work",
		credentialGeneration: "generation-1",
	},
	name: "codex-work",
};
const moved: AgentAccountMoveNoticeV1 = {
	kind: "account_move",
	stoppedBy: "usage_limit",
	provider: "codex",
	fromProvider: "claude",
	revision: "account-move",
};
const policy: RecoveryPolicy = {
	schemaVersion: 1,
	providerId: "claude",
	revision: 4,
	enabled: true,
	accounts: [],
	continueAfterReset: true,
	groups: [{ name: "Both jobs", accounts: ["work", "default"] }],
	activatedAtMs: 1,
	updatedAtMs: 1,
};
const allow = () =>
	t("agents.chat.notice.byItself.allow", { provider: "Codex" });

/** Each test reads its own backend: a window keeps what it read of one. */
let backend = 0;
function show(
	notice = moved,
	binding: Partial<AgentInteractionBindingV1> = {},
) {
	return render(
		<ChatLoginContext.Provider
			value={{
				backendProfileId: `backend-${backend}`,
				binding: {
					providerId: "codex",
					executionProfile: {
						kind: "credential_reference",
						reference_id: "codex-work",
						credential_generation: "generation-1",
					},
					...binding,
				} as AgentInteractionBindingV1,
			}}
		>
			<ChatGoOnByItself notice={notice} />
		</ChatLoginContext.Provider>,
	);
}
function backendSays(
	goOnWith: RecoveryAccount[] | null,
	terminalsGoOnWith: RecoveryAccount[] | null = null,
) {
	mocks.get.mockImplementation(async (providerId: string) => ({
		providerId,
		policy,
		profiles: [],
		agentRan: null,
		ownConversations: null,
		logins: null,
		goOnWith,
		terminalsGoOnWith,
		routeAuthority: testDureBackendRouteAuthority(
			`backend-${backend}`,
			"generation-1",
			`backend-${backend}`,
		),
	}));
}
beforeEach(() => {
	backend += 1;
	vi.clearAllMocks();
	mocks.missing = [];
	mocks.put.mockResolvedValue({ ...policy, revision: 5 });
});
afterEach(cleanup);

it("allows the next move in one press, beside the recovery settings as they are", async () => {
	backendSays([]);
	show();
	fireEvent.click(await screen.findByRole("button", { name: allow() }));
	expect(
		await screen.findByText(
			t("agents.chat.notice.byItself.on", { provider: "Codex" }),
		),
	).toBeTruthy();
	expect(mocks.put).toHaveBeenCalledOnce();
	expect(mocks.put.mock.calls[0]?.[0]).toMatchObject({
		providerId: "claude",
		expectedRevision: 4,
		enabled: true,
		continueAfterReset: true,
		groups: policy.groups,
		goOnWith: [codex],
	});
});

it("allows terminal agents on their own, and saves both lists as they then are (#2857)", async () => {
	const home = { ...codex, name: "home" };
	backendSays([home], []);
	render(
		<GoOnByItself
			list="terminalsGoOnWith"
			backendProfileId={`backend-${backend}`}
			from="claude"
			to="codex"
			stoppedBy="usage_limit"
			executionProfile={{
				kind: "credential_reference",
				reference_id: "codex-work",
				credential_generation: "generation-1",
			}}
		/>,
	);
	fireEvent.click(await screen.findByRole("button", { name: allow() }));
	expect(
		await screen.findByText(
			t("agents.chat.notice.byItself.onTerminal", { provider: "Codex" }),
		),
	).toBeTruthy();
	expect(mocks.put.mock.calls[0]?.[0]).toMatchObject({
		goOnWith: [home],
		terminalsGoOnWith: [codex],
	});
});

it("offers it again once the settings turned it off", async () => {
	backendSays([]);
	show();
	fireEvent.click(await screen.findByRole("button", { name: allow() }));
	expect(
		await screen.findByText(
			t("agents.chat.notice.byItself.on", { provider: "Codex" }),
		),
	).toBeTruthy();
	const known = knownBackendLogins(`backend-${backend}`, "claude");
	if (!known) throw new Error("the line read the registry");
	act(() =>
		publishRecoverySettings("claude", known, { ...known, goOnWith: [] }),
	);
	expect(
		screen.queryByText(
			t("agents.chat.notice.byItself.on", { provider: "Codex" }),
		),
	).toBeNull();
	expect(screen.getByRole("button", { name: allow() })).toBeTruthy();
});

it("says when it couldn't, and can be pressed again", async () => {
	backendSays([]);
	mocks.put.mockRejectedValueOnce(new Error("provider_recovery_conflict"));
	show();
	fireEvent.click(await screen.findByRole("button", { name: allow() }));
	expect(
		await screen.findByText(t("agents.chat.notice.byItself.failed")),
	).toBeTruthy();
	fireEvent.click(screen.getByRole("button", { name: allow() }));
	expect(
		await screen.findByText(
			t("agents.chat.notice.byItself.on", { provider: "Codex" }),
		),
	).toBeTruthy();
});

it("offers nothing that is allowed already, or that this backend can't do", async () => {
	for (const said of [[codex], null]) {
		backend += 1;
		backendSays(said);
		const view = show();
		await vi.waitFor(() => expect(mocks.get).toHaveBeenCalled());
		await act(async () => {});
		expect(view.container.textContent).toBe("");
		// Nothing to offer, so the other provider's groups don't matter.
		expect(mocks.get).toHaveBeenCalledTimes(1);
		view.unmount();
		mocks.get.mockClear();
	}
});

it("offers nothing where a group keeps the login's agents with its own provider (#4643)", async () => {
	backendSays([]);
	const read = mocks.get.getMockImplementation();
	mocks.get.mockImplementation(async (providerId: string) => ({
		...(await read?.(providerId)),
		...(providerId === "codex" && {
			policy: {
				...policy,
				providerId,
				groups: [{ name: "Client", accounts: ["codex-work", "codex-home"] }],
			},
		}),
	}));
	const view = show();
	await vi.waitFor(() => expect(mocks.get).toHaveBeenCalledTimes(2));
	await act(async () => {});
	expect(view.container.textContent).toBe("");
});

it("asks no backend for a move it can't make by itself", () => {
	backendSays([]);
	const { fromProvider: _, ...earlier } = moved;
	const { stoppedBy: __, ...unlimited } = moved;
	for (const view of [
		show(earlier),
		show(unlimited),
		show(moved, { providerId: "claude" }),
		show(moved, { executionProfile: { kind: "provider_default" } }),
	])
		expect(view.container.textContent).toBe("");
	expect(mocks.get).not.toHaveBeenCalled();
});

it("offers the way back to Claude in a Chat where the backend goes there by itself (#2857)", async () => {
	const back = { ...moved, provider: "claude", fromProvider: "codex" } as const;
	const login = {
		providerId: "claude",
		executionProfile: {
			kind: "credential_reference",
			reference_id: "claude-work",
			credential_generation: "generation-1",
		},
	} as const;
	backendSays([], []);
	mocks.missing = ["account_recovery.go_on_with.to_claude.v1"];
	const older = show(back, login);
	await act(async () => {});
	expect(older.container.textContent).toBe("");
	expect(mocks.get).not.toHaveBeenCalled();
	older.unmount();

	backend += 1;
	backendSays([], []);
	mocks.missing = [];
	show(back, login);
	const name = t("agents.chat.notice.byItself.allow", { provider: "Claude Code" });
	fireEvent.click(await screen.findByRole("button", { name }));
	expect(await screen.findByText(t("agents.chat.notice.byItself.on", { provider: "Claude Code" }))).toBeTruthy();
	expect(mocks.put.mock.calls[0]?.[0]).toMatchObject({
		providerId: "codex",
		goOnWith: [{ profile: { providerId: "claude", referenceId: "claude-work" } }],
		terminalsGoOnWith: [],
	});
});

it("offers a terminal the way back to Claude where the backend goes there by itself (#2857)", async () => {
	const line = () => (
		<GoOnByItself
			list="terminalsGoOnWith"
			backendProfileId={`backend-${backend}`}
			from="codex"
			to="claude"
			stoppedBy="usage_limit"
			executionProfile={{
				kind: "credential_reference",
				reference_id: "claude-work",
				credential_generation: "generation-1",
			}}
		/>
	);
	backendSays([], []);
	// One that takes only Chats back there.
	mocks.missing = ["account_recovery.terminals_go_on_with.to_claude.v1"];
	const older = render(line());
	await act(async () => {});
	expect(older.container.innerHTML).toBe("");
	expect(mocks.get).not.toHaveBeenCalled();
	older.unmount();

	backend += 1;
	backendSays([], []);
	mocks.missing = [];
	render(line());
	const name = t("agents.chat.notice.byItself.allow", { provider: "Claude Code" });
	fireEvent.click(await screen.findByRole("button", { name }));
	expect(await screen.findByText(t("agents.chat.notice.byItself.onTerminal", { provider: "Claude Code" }))).toBeTruthy();
	expect(mocks.put.mock.calls[0]?.[0]).toMatchObject({
		providerId: "codex",
		goOnWith: [],
		terminalsGoOnWith: [{ profile: { providerId: "claude", referenceId: "claude-work" } }],
	});
});
