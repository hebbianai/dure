// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useStore } from "@/store";
import { type AccountProfile, PROVIDERS } from "@/types";

const mocks = vi.hoisted(() => ({
	getDockview: vi.fn(),
	openCommandTerminalOn: vi.fn(),
	openCommandTerminalPanel: vi.fn(),
	refreshProviderUsage: vi.fn(),
	clearLoginIdentityCache: vi.fn(),
}));

vi.mock("@/lib/workspace/dock/dockRegistry", () => ({
	getDockview: mocks.getDockview,
}));
vi.mock("@/lib/workspace/dock/openCommandTerminal", () => ({
	openCommandTerminalOn: mocks.openCommandTerminalOn,
	openCommandTerminalPanel: mocks.openCommandTerminalPanel,
}));
vi.mock("@/lib/usage/providerUsageRefresh", () => ({
	refreshProviderUsage: mocks.refreshProviderUsage,
}));
vi.mock("@/lib/agents/loginIdentity", () => ({
	clearLoginIdentityCache: mocks.clearLoginIdentityCache,
}));

import {
	openProviderSignIn,
	providerAccountRemoval,
	providerSignIn,
} from "@/lib/agents/providerSignIn";
import {
	providerAccountRemoveCmd,
	providerLoginCmd,
} from "@/lib/agents/providers";
import { t } from "@/lib/i18n";

const api = { id: "dockview-1" };

beforeEach(() => {
	mocks.getDockview.mockReset().mockReturnValue(api);
	mocks.openCommandTerminalOn.mockReset();
	mocks.openCommandTerminalPanel.mockReset();
	mocks.refreshProviderUsage.mockReset().mockResolvedValue({});
	mocks.clearLoginIdentityCache.mockReset();
	useStore.setState({
		spaces: [{ id: "space-1", name: "Main" }],
		activeSpaceId: "space-1",
		accounts: [],
	});
	useWindowSidebarStore.getState().setTab("spaces");
	useWindowSidebarStore.getState().setTab("work");
});

afterEach(() => {
	useWindowSidebarStore.getState().setTab("spaces");
});

describe("openProviderSignIn", () => {
	it("reveals the active Space in front of Work when opening a sign-in pane", () => {
		const account: AccountProfile = {
			id: "acc-agy",
			provider: "antigravity",
			name: "agy-work",
			dir: "/tmp/antigravity-work",
		};
		expect(useWindowSidebarStore.getState().tab).toBe("work");

		expect(openProviderSignIn("antigravity", "agy-work", account)).toBe(true);

		expect(useWindowSidebarStore.getState().tab).toBe("spaces");
		expect(mocks.openCommandTerminalOn).toHaveBeenCalledWith(api, {
			title: t("common.loginWithName", { provider: PROVIDERS.antigravity.label, name: "agy-work" }),
			command: providerLoginCmd("antigravity", account),
			closeOnSuccess: true,
			onExit: expect.any(Function),
		});
	});

	it("refreshes usage and clears login identity cache when sign-in succeeds", () => {
		const account: AccountProfile = {
			id: "acc-agy",
			provider: "antigravity",
			name: "agy-work",
			dir: "/tmp/antigravity-work",
		};
		useStore.setState({ accounts: [account] });
		openProviderSignIn("antigravity", "agy-work", account);

		const options = mocks.openCommandTerminalOn.mock.calls[0]?.[1] as {
			onExit?: (receipt: { exitCode?: number }) => void;
		};
		// Failed or interrupted sign-in does not trigger a usage refresh.
		options.onExit?.({ exitCode: 1 });
		options.onExit?.({});
		expect(mocks.refreshProviderUsage).not.toHaveBeenCalled();
		expect(mocks.clearLoginIdentityCache).not.toHaveBeenCalled();

		// Clean exit clears cached identity and refreshes the provider's usage.
		options.onExit?.({ exitCode: 0 });
		expect(mocks.clearLoginIdentityCache).toHaveBeenCalledWith(
			"antigravity",
			account.dir,
		);
		expect(mocks.refreshProviderUsage).toHaveBeenCalledWith("antigravity", [
			account,
		]);
	});

	it("does not trigger usage refresh for providers without usage checks", () => {
		openProviderSignIn("gemini", "Default");
		const options = mocks.openCommandTerminalOn.mock.calls[0]?.[1] as {
			onExit?: (receipt: { exitCode?: number }) => void;
		};
		options.onExit?.({ exitCode: 0 });
		expect(mocks.clearLoginIdentityCache).toHaveBeenCalledWith(
			"gemini",
			undefined,
		);
		expect(mocks.refreshProviderUsage).not.toHaveBeenCalled();
	});

	it("waits for an unmounted active Space via openCommandTerminalPanel and returns false when no Space exists", () => {
		mocks.getDockview.mockReturnValue(undefined);
		expect(openProviderSignIn("codex", "Default")).toBe(true);
		expect(mocks.openCommandTerminalPanel).toHaveBeenCalledWith(
			"space-1",
			expect.objectContaining({ closeOnSuccess: true }),
		);

		mocks.openCommandTerminalPanel.mockReset();
		useStore.setState({ spaces: [], activeSpaceId: "missing" });
		expect(openProviderSignIn("codex", "Default")).toBe(false);
		expect(mocks.openCommandTerminalPanel).not.toHaveBeenCalled();
		expect(useWindowSidebarStore.getState().tab).toBe("work");
	});
});

describe("providerAccountRemoval", () => {
	const account: AccountProfile = {
		id: "acc-agy",
		provider: "antigravity",
		name: "agy-work",
		dir: "/tmp/antigravity-work",
	};

	it("names the account and runs the backend's own removal", () => {
		const command = providerAccountRemoveCmd(account);
		expect(command).toBeTruthy();
		expect(providerAccountRemoval(account)).toEqual({
			label: t("common.removeWithName", { provider: PROVIDERS.antigravity.label, name: "agy-work" }),
			action: { kind: "command", command },
			// The app forgets the account as it starts, so it goes on alone.
			finishesAlone: true,
		});
	});

	it("has nothing to run for an account whose folder stays", () => {
		expect(providerAccountRemoval({ ...account, provider: "codex" })).toBeUndefined();
	});
});

describe("providerSignIn", () => {
	it("uses the local backend sign-in dialog for managed accountsThroughDure accounts", () => {
		const account: AccountProfile = {
			id: "acc-agy",
			provider: "antigravity",
			name: "agy-work",
			dir: "/tmp/antigravity-work",
		};
		expect(providerSignIn("antigravity", "agy-work", account)).toMatchObject({
			label: t("common.loginWithName", {
				provider: PROVIDERS.antigravity.label,
				name: "agy-work",
			}),
			action: { kind: "backend", directory: "antigravity-work" },
			login: {
				profileId: "local",
				provider: "antigravity",
				account: "agy-work",
			},
		});
	});

	it("keeps terminal command sign-in for default logins and non-backend providers", () => {
		const claude: AccountProfile = {
			id: "acc-claude",
			provider: "claude",
			name: "work",
			dir: "/tmp/claude-work",
		};
		expect(providerSignIn("antigravity", "Default")).toMatchObject({
			action: { kind: "command", command: providerLoginCmd("antigravity") },
		});
		expect(providerSignIn("claude", "work", claude)).toMatchObject({
			action: { kind: "command", command: providerLoginCmd("claude", claude) },
		});
	});
});
