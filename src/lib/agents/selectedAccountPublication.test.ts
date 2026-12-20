// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	publishDureSelectedAccounts,
	registerDureProviderCredentialProfile,
} from "@/lib/ipc/dureProviderCredentialProfile";
import { publishCliLaunchAnswers } from "@/lib/ipc/cliLaunchAnswers";
import { useStore } from "@/store";
import type { AccountProfile, Provider } from "@/types";
import {
	createSelectedAccountPublisher,
	startSelectedAccountPublication,
} from "./selectedAccountPublication";

vi.mock("@/lib/ipc/cliLaunchAnswers", () => ({
	publishCliLaunchAnswers: vi.fn(async () => {}),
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
	const register = vi.fn(async (_account: AccountProfile) => {});
	const publish = vi.fn(
		async (_accounts: Partial<Record<Provider, string>>) => {},
	);
	return {
		state,
		register,
		publish,
		published: () => publish.mock.calls.map(([accounts]) => accounts),
		run: createSelectedAccountPublisher({
			readState: () => (state.hydrated ? state : null),
			register,
			publish,
		}),
	};
}

describe("selected account publication", () => {
	beforeEach(() => {
		vi.spyOn(console, "warn").mockImplementation(() => {});
	});
	afterEach(() => {
		vi.restoreAllMocks();
	});

	it("registers and publishes the whole selection, once per selection", async () => {
		const f = fixture();
		f.state.activeAccounts = { codex: "team", claude: "work" };
		await f.run();
		await f.run();
		expect(f.register.mock.calls.map(([{ id }]) => id)).toEqual([
			"work",
			"team",
		]);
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
		expect(f.register).not.toHaveBeenCalled();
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
		expect(f.register).toHaveBeenCalledTimes(2);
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
