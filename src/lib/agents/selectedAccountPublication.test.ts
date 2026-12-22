// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { forgetDureProviderCredentialProfile } from "@/lib/ipc/dureAccountNames";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import {
	publishDureSelectedAccounts,
	registerDureProviderCredentialProfile,
} from "@/lib/ipc/dureProviderCredentialProfile";
import { publishCliLaunchAnswers } from "@/lib/ipc/cliLaunchAnswers";
import { useStore } from "@/store";
import type { AccountProfile, Provider } from "@/types";
import {
	createSelectedAccountPublisher,
	forgetAccountRegistration,
	startSelectedAccountPublication,
} from "./selectedAccountPublication";

vi.mock("@/lib/ipc/cliLaunchAnswers", () => ({
	publishCliLaunchAnswers: vi.fn(async () => {}),
}));
vi.mock("@/lib/ipc/dureAccountNames", () => ({
	forgetDureProviderCredentialProfile: vi.fn(async () => true),
}));
vi.mock("@/lib/ipc/dureProviderCredentialProfile", async (original) => ({
	...(await original<
		typeof import("@/lib/ipc/dureProviderCredentialProfile")
	>()),
	publishDureSelectedAccounts: vi.fn(async () => {}),
	registerDureProviderCredentialProfile: vi.fn(async () => {}),
}));

const account = (id: string, provider: Provider): AccountProfile =>
	({
		id,
		provider,
		name: id,
		dir: `/accounts/${provider}-${id}`,
	}) as AccountProfile;

function fixture() {
	const state = {
		hydrated: true,
		accounts: [
			account("work", "claude"),
			account("home", "claude"),
			account("team", "codex"),
		],
		activeAccounts: { claude: "work" } as Partial<Record<Provider, string>>,
	};
	const register = vi.fn(
		async (_account: Pick<AccountProfile, "id" | "provider" | "dir">) => {},
	);
	const forget = vi.fn(
		async (_account: Pick<AccountProfile, "id" | "provider">) => {},
	);
	const publish = vi.fn(
		async (_accounts: Partial<Record<Provider, string>>) => {},
	);
	return {
		state,
		register,
		forget,
		publish,
		registered: () => register.mock.calls.map(([{ id }]) => id),
		published: () => publish.mock.calls.map(([accounts]) => accounts),
		run: createSelectedAccountPublisher({
			readState: () => (state.hydrated ? state : null),
			register,
			forget,
			publish,
		}),
	};
}

const unanswered = () =>
	new DureBackendRequestError("backend_transport_unavailable", "no answer", {
		kind: "transport",
	});

describe("selected account publication", () => {
	beforeEach(() => {
		vi.spyOn(console, "warn").mockImplementation(() => {});
	});
	afterEach(() => {
		vi.restoreAllMocks();
	});

	it("registers every listed account and publishes the selection, once per change", async () => {
		const f = fixture();
		f.state.activeAccounts = { codex: "team", claude: "work" };
		await f.run();
		await f.run();
		expect(f.registered()).toEqual(["work", "home", "team"]);
		expect(f.published()).toEqual([{ claude: "work", codex: "team" }]);

		f.state.activeAccounts = { claude: undefined, codex: "team" };
		await f.run();
		expect(f.published()[1]).toEqual({ codex: "team" });
	});

	it("publishes an empty selection, so an earlier account is not used", async () => {
		const f = fixture();
		f.state.activeAccounts = {};
		await f.run();
		expect(f.published()).toEqual([{}]);
		expect(f.registered()).toEqual(["work", "home", "team"]);
	});

	it("registers an account added to the list, and none the registry can't take", async () => {
		const f = fixture();
		await f.run();
		f.state.accounts = [
			...f.state.accounts,
			account("new", "claude"),
			{ ...account("odd", "claude"), dir: "/accounts/not-claude" },
		];
		await f.run();
		expect(f.registered().slice(3)).toEqual(["work", "home", "team", "new"]);
		expect(f.published()).toEqual([{ claude: "work" }]);
	});

	it("waits for the saved selection instead of publishing the store's defaults", async () => {
		const f = fixture();
		f.state.hydrated = false;
		await f.run();
		expect(f.publish).not.toHaveBeenCalled();
		f.state.hydrated = true;
		await f.run();
		expect(f.published()).toEqual([{ claude: "work" }]);
	});

	it("publishes a change made during a publication after it", async () => {
		const f = fixture();
		f.publish.mockImplementationOnce(async () => {
			f.state.activeAccounts = { claude: "home" };
			await f.run();
		});
		await f.run();
		expect(f.published()).toEqual([{ claude: "work" }, { claude: "home" }]);
	});

	it("tries a failed publication again on the next call", async () => {
		const f = fixture();
		f.publish.mockRejectedValueOnce(new Error("backend offline"));
		await f.run();
		await f.run();
		await f.run();
		expect(f.published()).toEqual([{ claude: "work" }, { claude: "work" }]);
	});

	it("still publishes an account whose registration is refused", async () => {
		const f = fixture();
		f.register.mockRejectedValueOnce(new Error("profile unavailable"));
		await f.run();
		expect(f.published()).toEqual([{ claude: "work" }]);
		await f.run();
		expect(f.register).toHaveBeenCalledTimes(6);
	});

	it("forgets a removed account after a registration of it already on its way, and registers it no more", async () => {
		const f = fixture();
		let release!: () => void;
		f.register.mockImplementation(async ({ id }) => {
			if (id === "home") await new Promise<void>((resolve) => (release = resolve));
		});
		const publishing = f.run();
		const [home] = f.state.accounts.filter(({ id }) => id === "home");
		f.state.accounts = f.state.accounts.filter(({ id }) => id !== "home");
		await f.run.forget(home);
		expect(f.forget).not.toHaveBeenCalled();
		release();
		await publishing;
		expect(f.forget.mock.calls).toEqual([[home]]);
		const registeredHome = f.register.mock.calls.findIndex(
			([{ id }]) => id === "home",
		);
		expect(f.register.mock.invocationCallOrder[registeredHome]).toBeLessThan(
			f.forget.mock.invocationCallOrder[0],
		);
		expect(f.registered().slice(3)).toEqual(["work", "team"]);
	});

	it("forgets again on the next call only when the backend gave no answer", async () => {
		const f = fixture();
		const [work, home] = f.state.accounts;
		f.state.accounts = [f.state.accounts[2]];
		f.forget.mockRejectedValueOnce(unanswered());
		await f.run.forget(work);
		expect(f.forget.mock.calls).toEqual([[work]]);
		await f.run();
		await f.run();
		expect(f.forget.mock.calls).toEqual([[work], [work]]);
		f.forget.mockRejectedValueOnce(new Error("refused"));
		await f.run.forget(home);
		await f.run();
		expect(f.forget.mock.calls).toEqual([[work], [work], [home]]);
	});

	it("keeps registered an account listed again under the same ID", async () => {
		const f = fixture();
		await f.run.forget(f.state.accounts[0]);
		expect(f.forget).not.toHaveBeenCalled();
		expect(f.registered()).toEqual(["work", "home", "team"]);
	});
});

describe("the app's selected account publication", () => {
	it("follows the accounts selected in the app until it stops", async () => {
		useStore.setState({
			accounts: [account("work", "claude")],
			activeAccounts: {},
		});
		const publish = vi.mocked(publishDureSelectedAccounts);
		const stop = startSelectedAccountPublication();
		await vi.waitFor(() =>
			expect(publish).toHaveBeenLastCalledWith({
				appChannel: "stable",
				accounts: {},
			}),
		);

		useStore.getState().setActiveAccount("claude", "work");
		await vi.waitFor(() =>
			expect(publish).toHaveBeenLastCalledWith({
				appChannel: "stable",
				accounts: { claude: "work" },
			}),
		);
		expect(registerDureProviderCredentialProfile).toHaveBeenCalledWith({
			providerId: "claude",
			referenceId: "work",
			profileDirectoryName: "claude-work",
		});

		useStore.getState().removeAccount("work");
		await vi.waitFor(() =>
			expect(publish).toHaveBeenLastCalledWith({
				appChannel: "stable",
				accounts: {},
			}),
		);

		expect(forgetDureProviderCredentialProfile).not.toHaveBeenCalled();
		forgetAccountRegistration(account("work", "claude"));
		await vi.waitFor(() =>
			expect(forgetDureProviderCredentialProfile).toHaveBeenCalledWith({
				providerId: "claude",
				referenceId: "work",
			}),
		);

		stop();
		useStore.getState().setActiveAccount("claude", "other");
		window.dispatchEvent(new Event("focus"));
		await Promise.resolve();
		expect(publish).toHaveBeenCalledTimes(3);
	});
});

it("publishes the latest hydrated decisions in order without waiting for the backend", async () => {
	const send = vi.mocked(publishCliLaunchAnswers);
	send.mockClear();
	let release!: () => void;
	send.mockImplementationOnce(
		() =>
			new Promise<void>((resolve) => {
				release = resolve;
			}),
	);
	useStore.setState({
		accounts: [account("work", "claude")],
		activeAccounts: {},
		uiPrefs: { ...useStore.getState().uiPrefs, defaultAgentPane: "chat" },
	});
	const stop = startSelectedAccountPublication();
	try {
		expect(send).toHaveBeenCalledWith(
			expect.objectContaining({ interactionPreference: null }),
		);
		useStore.getState().setActiveAccount("claude", "work");
		useStore.getState().setUiPrefs({ defaultAgentPane: "terminal" });
		expect(send).toHaveBeenCalledTimes(1);
		release();
		await vi.waitFor(() => expect(send).toHaveBeenCalledTimes(2));
		expect(send.mock.calls[1][0]).toMatchObject({
			interactionPreference: "native_cli",
			providers: {
				claude: {
					active: { kind: "register", registration: { referenceId: "work" } },
				},
			},
		});
		useStore.getState().setUiPrefs({ defaultAgentPane: "chat" });
		await vi.waitFor(() =>
			expect(send.mock.calls[2][0].interactionPreference).toBeNull(),
		);
		useStore.getState().removeAccount("work");
		await vi.waitFor(() =>
			expect(send.mock.calls[3][0].providers.claude.named).not.toHaveProperty(
				"work",
			),
		);
	} finally {
		stop();
	}
});
