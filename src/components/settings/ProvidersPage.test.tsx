// @vitest-environment jsdom
// 이 페이지의 존재 이유가 "설치한 CLI로 이 앱이 무엇을 할 수 있는지"라서,
// 열거 대상이 계정 지원 셋으로 좁혀지면 나머지 CLI는 물어볼 곳이 사라진다.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";

const mocks = vi.hoisted(() => ({
	openStartSignIn: vi.fn(async (_action: unknown) => ({ sessionId: "shell-1", ownerId: "owner-1", close: async () => {} })),
	refreshInstalledProviders: vi.fn(),
	geminiExtensions: vi.fn(),
}));

vi.mock("@/lib/ipc/geminiExtension", () => ({ geminiExtensions: mocks.geminiExtensions }));
vi.mock("@/lib/work/startSignIn", () => ({ openStartSignIn: mocks.openStartSignIn }));
vi.mock("@/components/terminal/TerminalView", () => ({
	TerminalView: ({ onHmuxSessionExit }: { onHmuxSessionExit: (receipt: { exitCode?: number }) => void }) => (
		<>
			<button type="button" onClick={() => onHmuxSessionExit({ exitCode: 0 })}>exit 0</button>
			<button type="button" onClick={() => onHmuxSessionExit({ exitCode: 1 })}>exit 1</button>
		</>
	),
}));
vi.mock("@/lib/agents/agentInstalls", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/agents/agentInstalls")>()),
	refreshInstalledProviders: mocks.refreshInstalledProviders,
}));

vi.mock("@/lib/ipc", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc")>()),
	providerPreflight: vi.fn(async () => {
		throw new Error("no backend in test");
	}),
	providerWiringStatus: vi.fn(async () => {
		throw new Error("no backend in test");
	}),
	providerWiringFile: vi.fn(async () => {
		throw new Error("no backend in test");
	}),
}));

import { projectProviderCliUpdateNotice } from "@/lib/updates/providerCliUpdateSource";
import { resetUpdateNotices } from "@/lib/updates/updateNotice";
import { AccountsPage } from "@/components/settings/AccountsPage";
import { resetGeminiExtensionsForTest } from "@/lib/agents/geminiExtension";
import { availableProviders } from "@/lib/agents/agentInstalls";
import { isActiveProvider } from "@/lib/agents/providerCatalog";
import { accountProviders } from "@/lib/agents/providers";
import { t } from "@/lib/i18n";
import { providerPreflight, providerWiringStatus } from "@/lib/ipc";
import { useStore } from "@/store";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import { PROVIDERS, type Provider } from "@/types";

const setInstalled = (providers: Provider[]) => {
	useStore.setState({ installedAgents: providers });
};

const missingExtension = {
	authority: testDureBackendRouteAuthority("backend", "one"),
	source: "/dure/gemini-extensions/dure-lifecycle-v2",
	homes: [{ key: "a".repeat(64), directory: null, home: "/home/me", dismissed: true }],
};

beforeEach(() => {
	mocks.geminiExtensions.mockReset().mockResolvedValue(undefined);
	mocks.refreshInstalledProviders.mockReset().mockResolvedValue(true);
	useStore.setState({ uiPrefs: { ...useStore.getState().uiPrefs, interfaceMode: "pro" } });
	setInstalled([]);
});
afterEach(() => {
	cleanup();
	resetGeminiExtensionsForTest();
	useStore.setState({ installedAgents: [] });
});

const singleLoginProviders = ["goose", "droid"] as const;

describe("ProvidersPage 열거", () => {
	it("설치가 감지된 CLI를 계정 지원 여부와 무관하게 싣는다", async () => {
		setInstalled([...singleLoginProviders, "amp"]);
		render(<AccountsPage embedded />);
		await waitFor(() => expect(screen.getByText(PROVIDERS.amp.label)).toBeTruthy());
		for (const id of singleLoginProviders) {
			expect(!!screen.queryByText(PROVIDERS[id].label, { selector: "section span" })).toBe(isActiveProvider(id));
		}
		// core 셋은 감지와 무관하게 항상 실린다.
		for (const provider of accountProviders().filter((id) => PROVIDERS[id].core)) {
			expect(screen.getByText(PROVIDERS[provider].label)).toBeTruthy();
		}
		// 설치가 감지되지 않은 비-core는 싣지 않는다.
		expect(screen.queryByText(PROVIDERS.kilocode.label)).toBeNull();
	});

	// 계정 분리를 못 하는 provider에 "시스템 기본값" 행을 그리면 계정 기능이
	// 있는 것처럼 읽힌다.
	it("계정 분리를 지원하지 않는 provider에는 활성 계정 행을 그리지 않는다", async () => {
		const active = singleLoginProviders.filter(isActiveProvider);
		expect(active.length).toBeGreaterThan(0);
		setInstalled(active);
		render(<AccountsPage embedded />);
		for (const id of active) {
			const section = (await screen.findByText(PROVIDERS[id].label, { selector: "section span" })).closest("section") as HTMLElement;
			expect(within(section).queryByText(t("settings.agents.next"))).toBeNull();
		}
		const claude = screen.getByText(PROVIDERS.claude.label).closest("section") as HTMLElement;
		expect(within(claude).getByText(t("settings.agents.next"))).toBeTruthy();
	});
});

describe("ProvidersPage 능력 표", () => {
	it("shows one capability score when each provider’s details are opened", async () => {
		setInstalled([]);
		render(<AccountsPage embedded />);
		for(const provider of availableProviders()){
			const row=within(screen.getByText(PROVIDERS[provider].label).closest("section")!);
			fireEvent.click(row.getByText(t("common.details")));
			expect(await row.findAllByText("이 앱이 쓸 수 있는 것")).toHaveLength(1);
		}
	});

	it("names the permission choice instead of the Oh My Pi switch in Details", async () => {
		setInstalled(["oh-my-pi"]);
		render(<AccountsPage embedded />);
		const label = await screen.findByText(PROVIDERS["oh-my-pi"].label, { selector: "section span" });
		const section = label.closest("section")!;
		fireEvent.click(within(section).getByText(t("common.details")));
		await within(section).findByText(t("settings.providers.capability.sectionTitle"));
		expect(section.textContent).not.toContain("--approval-mode");
		expect(within(section).getByText(t("agents.chat.permissionSkip"))).toBeTruthy();
	});

	it("shows the command for each supported capability in Details", async () => {
		setInstalled([]);
		render(<AccountsPage embedded />);
		const claude = await waitFor(
			() => screen.getByText(PROVIDERS.claude.label).closest("section") as HTMLElement,
		);
		fireEvent.click(within(claude).getByText(t("common.details")));
		expect(await within(claude).findByText("이어서 하기")).toBeTruthy();
		// "지원함"만 쓰면 그게 무엇으로 되는지 알 수 없다.
		expect(within(claude).getByText(PROVIDERS.claude.resumeCmd as string)).toBeTruthy();
	});
});

it("does not expose installed Pro-only provider settings in Basic", async () => {
	mocks.geminiExtensions.mockResolvedValue(missingExtension);
	useStore.setState({
		installedAgents: ["gemini"],
		uiPrefs: { ...useStore.getState().uiPrefs, interfaceMode: "basic" },
	});
	render(<AccountsPage embedded />);
	await waitFor(() =>
		expect(screen.getByText(PROVIDERS.claude.label)).toBeTruthy(),
	);
	expect(screen.queryByText(PROVIDERS.gemini.label)).toBeNull();
});

describe("ProvidersPage install", () => {
	beforeEach(() => {
		setDesktopPlatform("macos");
		mocks.openStartSignIn.mockClear();
		vi.mocked(providerPreflight).mockImplementation(async () => {
			throw new Error("no backend in test");
		});
	});

	it("omits a remote Gemini disclosure when the server has no missing homes", async () => {
		const authority = testDureBackendRouteAuthority("backend", "one", "studio");
		mocks.geminiExtensions.mockResolvedValue({ ...missingExtension, authority, homes: [] });
		await act(async () => {
			render(<AccountsPage embedded target={{ route: "providers", server: "studio", provider: "gemini" }} />);
		});
		expect(mocks.geminiExtensions.mock.calls[0][0]).toBe("studio");
		expect(screen.queryByText(PROVIDERS.gemini.label)).toBeNull();
	});

	it("keeps the remote confirmation after installing the last missing Gemini home in Settings", async () => {
		const server = { id: "studio", name: "Studio", host: "backend.example.test", port: 22, user: "dure", auth: "auto" } as const;
		const previous = useStore.getState().sshHosts;
		const authority = testDureBackendRouteAuthority("backend", "one", server.id);
		useStore.setState({ sshHosts: [server] });
		try {
			mocks.geminiExtensions.mockResolvedValue({ ...missingExtension, authority });
			render(<AccountsPage embedded target={{ route: "providers", server: server.id, provider: "gemini" }} />);
			fireEvent.click(await screen.findByText(t("agents.geminiExtension.install")));
			const exit = await screen.findByText("exit 0");
			mocks.geminiExtensions.mockResolvedValue({ ...missingExtension, authority, homes: [] });
			fireEvent.click(exit);
			expect(await screen.findByText(t("agents.geminiExtension.installed"))).toBeTruthy();
			expect(screen.queryByText(t("agents.geminiExtension.settings"))).toBeNull();
			expect(screen.queryByRole("dialog")).toBeNull();
		} finally {
			cleanup();
			useStore.setState({ sshHosts: previous });
		}
	});

	it("keeps a dismissed Gemini offer through failure and cancellation until installation is verified", async () => {
		setInstalled(["gemini"]);
		mocks.geminiExtensions.mockResolvedValue(missingExtension);
		render(<AccountsPage embedded target={{ route: "providers", provider: "gemini" }} />);
		const offer = t("agents.geminiExtension.settings");
		const install = t("agents.geminiExtension.install");
		expect(await screen.findByText(offer)).toBeTruthy();
		expect(screen.queryByRole("dialog")).toBeNull();
		fireEvent.click(screen.getByText(install));
		const dialog = await screen.findByRole("dialog", { name: t("agents.geminiExtension.title") });
		fireEvent.click(await within(dialog).findByText("exit 1"));
		expect(mocks.openStartSignIn).toHaveBeenCalledExactlyOnceWith({
			kind: "command", command: "exec env GEMINI_CLI_HOME='/home/me' gemini extensions install '/dure/gemini-extensions/dure-lifecycle-v2'",
		});
		expect(await within(dialog).findByText(t("common.retry"))).toBeTruthy();
		expect(screen.getByText(offer)).toBeTruthy();
		fireEvent.click(within(dialog).getByText(t("common.retry")));
		await within(dialog).findByText("exit 0");
		fireEvent.click(within(dialog).getByText(t("common.cancel")));
		await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
		expect(screen.queryByText(t("agents.geminiExtension.installed"))).toBeNull();
		fireEvent.click(screen.getByText(install));
		fireEvent.click(await screen.findByText("exit 0"));
		const retry = await screen.findByText(t("common.retry"));
		expect(screen.getByRole("dialog")).toBeTruthy();
		expect(screen.getByText(offer)).toBeTruthy();
		expect(screen.queryByText(t("agents.signIn.terminal.exitedWithCode", { code: 0 }))).toBeNull();
		expect(screen.queryByText(t("agents.signIn.terminal.exitedFailed"))).toBeNull();
		expect(screen.queryByText(t("agents.geminiExtension.installed"))).toBeNull();
		fireEvent.click(retry);
		const success = await screen.findByText("exit 0");
		mocks.geminiExtensions.mockResolvedValue({ ...missingExtension, homes: [] });
		fireEvent.click(success);
		expect(await screen.findByText(t("agents.geminiExtension.installed"))).toBeTruthy();
		expect(screen.queryByText(offer)).toBeNull();
		expect(screen.queryByRole("dialog")).toBeNull();
		mocks.geminiExtensions.mockResolvedValue(missingExtension);
		const now = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 2 * 60 * 1000 + 1);
		try {
			await act(async () => { fireEvent(window, new Event("focus")); });
			expect(screen.getByText(offer)).toBeTruthy();
			expect(screen.queryByText(t("agents.geminiExtension.installed"))).toBeNull();
		} finally {
			now.mockRestore();
		}
	});

	it("offers Install where a listed CLI is not installed, runs it over the page, and checks that CLI again after", async () => {
		const notFound = new Set<Provider>(["kimi"]);
		vi.mocked(providerPreflight).mockImplementation(async ({ provider }) => {
			if (!notFound.has(provider)) throw new Error("no backend in test");
			return { provider, ready: false, executable: false, status: "not_found", message: "kimi was not found on PATH." } as never;
		});
		render(<AccountsPage embedded />);
		const kimi = screen.getByText(PROVIDERS.kimi.label).closest("section") as HTMLElement;
		fireEvent.click(within(kimi).getByText(t("common.details")));
		const install = await waitFor(() =>
			within(kimi).getByRole("button", { name: t("agents.install.action", { provider: "Kimi Code" }) }),
		);
		const claude = screen.getByText(PROVIDERS.claude.label).closest("section") as HTMLElement;
		expect(within(claude).queryByRole("button", { name: t("agents.install.action", { provider: "Claude Code" }) })).toBeNull();

		fireEvent.click(install);

		expect(mocks.openStartSignIn).toHaveBeenCalledExactlyOnceWith({
			kind: "command",
			command: expect.stringContaining("https://code.kimi.com/kimi-code/install.sh"),
		});
		const dialog = await screen.findByRole("dialog", {
			name: t("agents.install.running", { provider: "Kimi Code" }),
		});
		notFound.delete("kimi");
		vi.mocked(providerPreflight).mockClear();
		mocks.refreshInstalledProviders.mockClear();
		fireEvent.click(await within(dialog).findByText("exit 0"));

		// The page is still there, and its row says so by itself.
		await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
		expect(mocks.refreshInstalledProviders).toHaveBeenCalledOnce();
		expect(vi.mocked(providerPreflight).mock.calls.map(([{ provider }]) => provider)).toEqual(["kimi"]);
		await waitFor(() =>
			expect(within(kimi).queryByRole("button", { name: t("agents.install.action", { provider: "Kimi Code" }) })).toBeNull(),
		);
	});

	// #2022: the row showed only the native side's English sentence, in every
	// language. The app's sentence leads; the native words stay beneath it.
	it("explains a CLI that is not ready in the app's language, the native words beneath", async () => {
		const native = "kimi --version exited with exit status: 1";
		const notFound = new Set<Provider>(["kimi"]);
		vi.mocked(providerPreflight).mockImplementation(async ({ provider, command }) => {
			if (!notFound.has(provider)) throw new Error("no backend in test");
			return { provider, command, ready: false, executable: false, status: "version_failed", message: native } as never;
		});
		render(<AccountsPage embedded />);
		const kimi = screen.getByText(PROVIDERS.kimi.label).closest("section") as HTMLElement;
		fireEvent.click(within(kimi).getByText(t("common.details")));
		await waitFor(() =>
			expect(within(kimi).getByText(t("settings.providers.cli.versionFailed", { command: "kimi" }))).toBeTruthy(),
		);
		expect(within(kimi).getByText(t("common.unverified"))).toBeTruthy();
		const words = within(kimi).getByText(native);
		expect(words.hasAttribute("data-selectable")).toBe(true);
		const sentence = within(kimi).getByText(t("settings.providers.cli.versionFailed", { command: "kimi" }));
		expect(sentence.compareDocumentPosition(words) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
	});

	it("leaves the CLI row's description empty while the check runs", async () => {
		vi.mocked(providerPreflight).mockImplementation(() => new Promise(() => {}));
		render(<AccountsPage embedded />);
		const kimi = screen.getByText(PROVIDERS.kimi.label).closest("section") as HTMLElement;
		fireEvent.click(within(kimi).getByText(t("common.details")));
		await waitFor(() => expect(within(kimi).getByText(t("common.checking"))).toBeTruthy());
		const title = within(kimi).getByText("CLI");
		expect(title.parentElement?.querySelector("p")).toBeNull();
	});

	it("does not call an unchecked CLI missing", async () => {
		render(<AccountsPage embedded />);
		const kimi = screen.getByText(PROVIDERS.kimi.label).closest("section") as HTMLElement;
		fireEvent.click(within(kimi).getByText(t("common.details")));
		await waitFor(() => expect(within(kimi).getByText(t("common.unverified"))).toBeTruthy());
		expect(within(kimi).queryByRole("button", { name: t("agents.install.action", { provider: "Kimi Code" }) })).toBeNull();
	});

	it("lists the installable agents that have no section yet, with the npm note", async () => {
		setInstalled(["gemini"]);
		render(<AccountsPage embedded />);
		const others = screen.getByText(t("settings.providers.install.title")).closest("details") as HTMLElement;
		expect(within(others).queryByRole("button", { name: t("agents.install.action", { provider: "Gemini CLI" }) })).toBeNull();
		expect(within(others).queryByRole("button", { name: t("agents.install.action", { provider: "Claude Code" }) })).toBeNull();
		for (const label of ["Pi", "Hermes Agent", "Qwen Code"]) {
			expect(within(others).getByRole("button", { name: t("agents.install.action", { provider: label }) })).toBeTruthy();
		}
		expect(within(others).getByText(t("onboarding.install.npmRequired", { providers: "Pi, Qwen Code" }))).toBeTruthy();

		fireEvent.click(within(others).getByRole("button", { name: t("agents.install.action", { provider: "Qwen Code" }) }));
		expect(mocks.openStartSignIn).toHaveBeenCalledExactlyOnceWith({
			kind: "command",
			command: expect.stringContaining("npm install -g @qwen-code/qwen-code@latest"),
		});
	});

	it("checks installed CLIs again when opened and on Check again, so one installed elsewhere joins the list", async () => {
		render(<AccountsPage embedded />);
		await waitFor(() => expect(mocks.refreshInstalledProviders).toHaveBeenCalledOnce());
		fireEvent.click(screen.getByRole("button", { name: t("common.recheck") }));
		expect(mocks.refreshInstalledProviders).toHaveBeenCalledTimes(2);
	});
});

it("distinguishes a pending or failed probe from a computer with no installed agents", async () => {
	mocks.refreshInstalledProviders.mockResolvedValueOnce(false).mockResolvedValue(true);
	vi.mocked(providerPreflight).mockRejectedValue(new Error("offline"));
	const view = render(<AccountsPage embedded />);
	const status = () => view.container.querySelector('[data-section=providers] > [role=status]')?.textContent;
	expect(status()).toBe(t("common.checking"));
	await waitFor(() => expect(status()).toBe(t("common.unverified")));
	vi.mocked(providerPreflight).mockImplementation(async ({provider}) =>
		({provider, ready:false, executable:false, status:"not_found", message:"Missing"} as never));
	fireEvent.click(screen.getByRole("button",{name:t("common.recheck")}));
	await waitFor(() => expect(status()).toBe(t("settings.agents.empty")));
	expect(screen.getByText(t("settings.providers.install.title")).closest("details")?.open).toBe(false);
});

it("shows known CLI problems and updates on closed rows without starting per-provider probes", async () => {
	setInstalled(["claude", "codex"]);
	projectProviderCliUpdateNotice({
		updates: [{ provider: "claude", installedVersion: "1", latestVersion: "2", plan: null, resolvedPath: null, docsUrl: "" }],
		indeterminate: [],
	});
	vi.mocked(providerPreflight).mockClear();
	vi.mocked(providerWiringStatus).mockResolvedValue({
		claude: { managedHooksPublished: true },
		codex: { overlay: { trustRekeyed: false } },
	} as never);
	try {
		render(<AccountsPage embedded />);
		const summary = (p: Provider) => screen.getByText(PROVIDERS[p].label).closest("summary")!;
		await waitFor(() => expect(summary("claude").textContent).toContain(t("settings.agentTooling.status.updateAvailable")));
		expect(summary("codex").textContent).toContain(t("settings.agents.hookTrust"));
		expect(providerPreflight).not.toHaveBeenCalled();
		expect(screen.queryByText("이 앱이 쓸 수 있는 것")).toBeNull();
		vi.mocked(providerPreflight).mockImplementation(
			async ({ provider }) => ({ provider, ready: false, status: "version_failed", message: "blocked" }) as never,
		);
		fireEvent.click(screen.getByRole("button", { name: t("common.recheck") }));
		await waitFor(() => expect(summary("codex").textContent).toContain(t("settings.providers.cli.unusable")));
	} finally {
		resetUpdateNotices();
	}
});
