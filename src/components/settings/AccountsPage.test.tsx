// @vitest-environment jsdom
// 시안 2496:59514 레이아웃 잠금 — "계정 추가"가 제공업체 헤더 줄로 올라오고,
// 그 아래에 있던 "계정 / 새 계정은 여기에 추가됩니다." 안내 줄은 사라진다.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { UsageRecentReport } from "@/lib/ipc";
import { codexLogin, servedLogin } from "@/test/loginUsageFixture";

const {
	checkWhenBehindMock,
	forgetAccountNameMock,
	openStartSignIn,
	showErrorToast,
	recoveryGet,
	recoveryPut,
	renameAccountMock,
	runBackendSignInMock,
	useBackendLoginRegistriesMock,
	useRecentUsageMock,
	useRegisteredAccountSyncMock,
} = vi.hoisted(() => {
	return {
		recoveryGet: vi.fn(),
		recoveryPut: vi.fn(),
		forgetAccountNameMock: vi.fn(
			async (_account: { id: string; provider: string }, _snapshots?: unknown) => {},
		),
		renameAccountMock: vi.fn(
			async (_id: string, _name: string): Promise<"renamed" | "taken" | "failed"> =>
				"renamed",
		),
		checkWhenBehindMock: vi.fn(async (_providers: readonly string[]) => {}),
		useRegisteredAccountSyncMock: vi.fn(
			():
				| { providerId: string; agentRan: unknown[] | null; profiles?: unknown[] }[]
				| undefined => undefined,
		),
		useBackendLoginRegistriesMock: vi.fn(
			(
				_profileId: string,
				_providers: readonly string[],
				_options: { open: boolean; observe: boolean },
			): ReadonlyMap<string, unknown> => new Map(),
		),
		useRecentUsageMock: vi.fn(() => ({
			u5: null as UsageRecentReport | null,
			u24: null as UsageRecentReport | null,
			collector: null,
			setCollector: vi.fn(),
		})),
		showErrorToast: vi.fn(),
		openStartSignIn: vi.fn(async (_action: unknown) => ({ sessionId: "shell-1", ownerId: "owner-1", close: async () => {} })),
		runBackendSignInMock: vi.fn(),
	};
});

// 배럴 전체를 대체하면 store가 쓰는 다른 export까지 조용히 사라진다 — 이 파일과
// 무관한 "No export is defined on the mock"으로 터지므로 원본 위에 얹는다.
vi.mock("@/lib/ipc", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc")>()),
	createAccountDir: vi.fn(async () => ({ dir: "/tmp/claude-work", created: true })),
	accountLoginIdentity: vi.fn(),
	codexSignInWarning: vi.fn(async () => null),
}));
vi.mock("@/lib/agents/accountProfilePreflight", () => ({
	preflightAccountProfileCreation: vi.fn(async () => {}),
}));
vi.mock("@/lib/toast", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/toast")>()),
	showErrorToast,
}));
vi.mock("@/lib/work/startSignIn", () => ({ openStartSignIn }));
vi.mock("@/lib/agents/backendSignIn", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/agents/backendSignIn")>()),
	runBackendSignIn: runBackendSignInMock,
}));
vi.mock("@/components/terminal/TerminalView", () => ({
	TerminalView: ({ onHmuxSessionExit }: { onHmuxSessionExit: (receipt: { exitCode?: number }) => void }) => (
		<>
			<button type="button" onClick={() => onHmuxSessionExit({ exitCode: 0 })}>exit 0</button>
			<button type="button" onClick={() => onHmuxSessionExit({ exitCode: 1 })}>exit 1</button>
		</>
	),
}));
vi.mock("@/components/usage/useRecentUsage", () => ({
	useRecentUsage: (...args: unknown[]) => ({
		checkWhenBehind: checkWhenBehindMock,
		...(useRecentUsageMock as (...args: unknown[]) => object)(...args),
	}),
}));
vi.mock("@/lib/agents/registeredAccountSync", () => ({
	useRegisteredAccountSync: useRegisteredAccountSyncMock,
}));
vi.mock("@/lib/agents/accountRename", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/agents/accountRename")>()),
	renameAccount: renameAccountMock,
	forgetAccountName: forgetAccountNameMock,
}));
vi.mock("@/lib/agents/backendLoginRegistry", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/agents/backendLoginRegistry")>()),
	useBackendLoginRegistries: useBackendLoginRegistriesMock,
}));
vi.mock("@/lib/ipc/dureAccountRecovery", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/dureAccountRecovery")>()),
	createAccountRecoveryClient: () => ({ get: recoveryGet, put: recoveryPut }),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ confirm: vi.fn(async () => false) }));
vi.mock("@tauri-apps/plugin-opener", () => ({
	openUrl: vi.fn(async () => {}),
	revealItemInDir: vi.fn(async () => {}),
}));

import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { AccountsPage } from "@/components/settings/AccountsPage";
import { signInTitle } from "@/lib/agents/chat/chatSignIn";
import { availableProviders } from "@/lib/agents/agentInstalls";
import { preflightAccountProfileCreation } from "@/lib/agents/accountProfilePreflight";
import { accountProviders, providerLoginCmd } from "@/lib/agents/providers";
import { setLang, t } from "@/lib/i18n";
import { momentLabel } from "@/lib/ui/moment";
import { type AccountLoginIdentity, accountLoginIdentity, codexSignInWarning, createAccountDir } from "@/lib/ipc";
import { useStore } from "@/store";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import { type AccountProfile, PROVIDERS, type Provider } from "@/types";

const createAccountDirMock = vi.mocked(createAccountDir);
const accountLoginIdentityMock = vi.mocked(accountLoginIdentity);
const login = (status: AccountLoginIdentity["status"]): AccountLoginIdentity => ({
	status,
	email: null,
	plan: null,
});
/** The provider holds no login for these `provider|directory` keys; an empty
 * directory is the provider's default login. */
const signOut = (...logins: string[]) =>
	accountLoginIdentityMock.mockImplementation(async (provider, dir) =>
		login(logins.includes(`${provider}|${dir ?? ""}`) ? "unauthenticated" : "authenticated"),
	);
const preflightAccountProfileCreationMock = vi.mocked(
	preflightAccountProfileCreation,
);

/** 첫 제공업체의 폼을 열고 이름을 채운 뒤 "추가"를 누른다. */
function submitFirstProvider(name = "work") {
	fireEvent.click(screen.getAllByRole("button", { name: /계정 추가/ })[0]);
	fireEvent.change(screen.getByPlaceholderText(/계정 이름/), { target: { value: name } });
	fireEvent.click(screen.getByRole("button", { name: "추가" }));
}

/** 설치 감지 결과를 고정한다 — 이 페이지는 이제 설치된 제공업체를 전부 싣는다. */
const setInstalled = (providers: Provider[]) => {
	useStore.setState({ installedAgents: providers });
};

const emptyUsage = () => ({
	input: 0,
	output: 0,
	cacheRead: 0,
	cacheWrite: 0,
	total: 0,
	usedPercent: null,
	usedPercentWeekly: null,
	resetsAt: null,
	weeklyResetsAt: null,
	rateLimits: [],
});

beforeEach(() => {
	useStore.setState({
		uiPrefs: { ...useStore.getState().uiPrefs, interfaceMode: "pro" },
	});
	signOut();
});

afterEach(() => {
	cleanup();
	useStore.setState({ accounts: [], activeAccounts: {}, installedAgents: [] });
	openStartSignIn.mockClear();
	runBackendSignInMock.mockReset();
	showErrorToast.mockClear();
	forgetAccountNameMock.mockClear();
	recoveryGet.mockReset();
	recoveryPut.mockReset();
	preflightAccountProfileCreationMock.mockReset();
	preflightAccountProfileCreationMock.mockResolvedValue();
	createAccountDirMock.mockReset();
	createAccountDirMock.mockResolvedValue({ dir: "/tmp/claude-work", created: true });
	useRegisteredAccountSyncMock.mockReset();
	useRegisteredAccountSyncMock.mockReturnValue(undefined);
	useBackendLoginRegistriesMock.mockReset();
	useBackendLoginRegistriesMock.mockReturnValue(new Map());
	useRecentUsageMock.mockReset();
	useRecentUsageMock.mockReturnValue({
		u5: null,
		u24: null,
		collector: null,
		setCollector: vi.fn(),
	});
	checkWhenBehindMock.mockClear();
});

/** The account providers this page lists without accounts: those detected
 * or core, and offered in the current interface mode. */
const listedAccountProviders = () =>
	accountProviders().filter((provider) => availableProviders().includes(provider));

describe("AccountsPage", () => {
	it("checks every provider's account readings again when the page opens behind schedule", () => {
		render(<AccountsPage />);
		expect(checkWhenBehindMock.mock.calls).toEqual([[["codex", "claude", "antigravity", "grok"]]]);
	});

	it("signs a new account in over the page, which reads it anew once that worked", async () => {
		render(<AccountsPage />);
		submitFirstProvider("login-close");
		await waitFor(() =>
			expect(openStartSignIn).toHaveBeenCalledExactlyOnceWith({
				kind: "command",
				command: providerLoginCmd(accountProviders()[0], useStore.getState().accounts[0]),
			}),
		);
		expect(useStore.getState().accounts).toHaveLength(1);
		const title = signInTitle(accountProviders()[0], "login-close");
		const dialog = await screen.findByRole("dialog", { name: title });
		accountLoginIdentityMock.mockClear();

		// One that failed stays to be read.
		fireEvent.click(await within(dialog).findByText("exit 1"));
		expect(screen.getByRole("dialog", { name: title })).toBeTruthy();
		expect(accountLoginIdentityMock).not.toHaveBeenCalled();

		fireEvent.click(within(dialog).getByText("exit 0"));
		await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
		await waitFor(() => expect(accountLoginIdentityMock).toHaveBeenCalled());
	});

	it("제공업체마다 헤더 줄에 계정 추가 버튼을 둔다", () => {
		render(<AccountsPage />);
		const providers = listedAccountProviders();
		expect(providers.length).toBeGreaterThan(0);
		expect(screen.getAllByRole("button", { name: /계정 추가/ })).toHaveLength(
			providers.length,
		);
		for (const provider of providers) {
			expect(screen.getByText(PROVIDERS[provider].label)).toBeTruthy();
		}
	});

	// The 24px slot contains only the official provider mark. A tinted tile
	// would make the mark read as an application icon instead.
	it("제공업체 심볼 뒤에 틴트 면을 깔지 않는다", () => {
		setInstalled(accountProviders());
		render(<AccountsPage />);
		for (const provider of listedAccountProviders()) {
			const label = screen.getByText(PROVIDERS[provider].label);
			// Inline marks render as SVG while image-backed providers render as img.
			const glyph = label.parentElement?.querySelector("svg, img");
			expect(glyph, provider).toBeTruthy();
			expect(glyph?.getAttribute("class") ?? "", provider).toContain("size-5");
			// A background utility on the wrapper would reintroduce the tinted tile.
			expect(glyph?.parentElement?.className ?? "", provider).not.toMatch(/\bbg-/);
		}
	});

	it("계정 목록 위의 중복 안내 줄을 더 이상 그리지 않는다", () => {
		render(<AccountsPage />);
		expect(screen.queryByText("새 계정은 여기에 추가됩니다.")).toBeNull();
	});

	it("관리 계정이 없으면 시스템 기본값 카드를 활성으로 보여준다", () => {
		render(<AccountsPage />);
		const providers = listedAccountProviders();
		expect(screen.getAllByText("시스템 기본값")).toHaveLength(providers.length);
		expect(screen.getAllByText("활성")).toHaveLength(providers.length);
	});

	it("각 계정 행에서 provider가 관측한 사용률과 reset을 바로 보여준다", () => {
		const nowSec = Math.floor(Date.now() / 1000);
		useStore.setState({
			accounts: [
				{
					id: "acc-hebbian98",
					provider: "codex",
					name: "hebbian98",
					dir: "/Users/test/.dure/accounts/codex-hebbian98",
				},
			],
			activeAccounts: { codex: "acc-hebbian98" },
		});
		useRecentUsageMock.mockReturnValue({
			u5: {
				claude: emptyUsage(),
				codex: emptyUsage(),
				codexAccounts: [],
				codexLogins: [
					{
						credentialId: null,
						capturedAt: nowSec,
						attemptedAt: nowSec,
						error: null,
						rateLimits: [
							{
								limitId: "codex",
								limitName: null,
								usedPercent: 7,
								usedPercentWeekly: null,
								resetsAt: nowSec + 2 * 60 * 60,
								weeklyResetsAt: null,
							},
						],
					},
					{
						credentialId: "acc-hebbian98",
						capturedAt: nowSec,
						attemptedAt: nowSec,
						error: null,
						rateLimits: [
							{
								limitId: "codex",
								limitName: null,
								usedPercent: null,
								usedPercentWeekly: 18,
								resetsAt: null,
								weeklyResetsAt: nowSec + 3 * 24 * 60 * 60,
							},
						],
					},
				].map(codexLogin),
			},
			u24: null,
			collector: null,
			setCollector: vi.fn(),
		});

		render(<AccountsPage />);
		const codexSection = screen.getByText(PROVIDERS.codex.label).closest("section");
		const scope = within(codexSection as HTMLElement);
		expect(scope.getByText("7%")).toBeTruthy();
		expect(scope.getByText("18%")).toBeTruthy();
		expect(scope.getByText(/3일 후 재설정|resets in 3 days/i)).toBeTruthy();
	});

	it("shows each Antigravity account's groups of models, and no usage line for the person's own login", () => {
		const nowSec = Math.floor(Date.now() / 1000);
		const quota = (group: string, window: string, usedPercent: number) => ({
			group,
			window,
			usedPercent,
			resetsAt: nowSec + 2 * 60 * 60,
		});
		useStore.setState({
			accounts: [
				{
					id: "acc-agy",
					provider: "antigravity",
					name: "agy-work",
					dir: "/Users/test/.dure/accounts/antigravity-work",
				},
			],
		});
		useRecentUsageMock.mockReturnValue({
			u5: {
				claude: emptyUsage(),
				codex: emptyUsage(),
				codexAccounts: [],
				antigravityLogins: [
					servedLogin("acc-agy", {
						capturedAt: nowSec,
						groupWindows: [
							quota("Gemini Models", "5h", 23),
							quota("Claude and GPT models", "5h", 0),
						],
					}),
				],
			},
			u24: null,
			collector: null,
			setCollector: vi.fn(),
		});

		render(<AccountsPage />);
		const section = screen.getByText(PROVIDERS.antigravity.label).closest("section");
		const scope = within(section as HTMLElement);
		expect(scope.getByText(/Gemini Models/)).toBeTruthy();
		expect(scope.getByText("23%")).toBeTruthy();
		expect(scope.getByText(/Claude and GPT models/)).toBeTruthy();
		expect(scope.queryByText(/No observed usage yet|아직 확인된 사용량 없음/)).toBeNull();
	});

	it("says which account no agent has run on through Dure yet", () => {
		useStore.setState({
			accounts: [
				{ id: "acc-used", provider: "claude", name: "used", dir: "/tmp/claude-used" },
				{ id: "acc-new", provider: "claude", name: "new", dir: "/tmp/claude-new" },
			],
		});
		useRegisteredAccountSyncMock.mockReturnValue([
			{
				providerId: "claude",
				agentRan: [
					{
						schemaVersion: 1,
						providerId: "claude",
						referenceId: "acc-used",
						credentialGeneration: "generation-used",
					},
				],
			},
		]);
		render(<AccountsPage />);
		const notes = document.querySelectorAll('[data-slot="account-note"]');
		expect(notes).toHaveLength(1);
		const row = notes[0]?.closest('[role="radio"]') as HTMLElement;
		expect(within(row).getByText("new")).toBeTruthy();
		expect(notes[0]?.textContent).toMatch(
			/아직 Dure에서 이 계정으로 실행한 에이전트가 없습니다|No agent has run on this account through Dure yet/,
		);
	});

	it("shows each Claude account's own model weekly window from the account usage check", () => {
		const nowSec = Math.floor(Date.now() / 1000);
		useStore.setState({
			accounts: [
				{
					id: "acc-work",
					provider: "claude",
					name: "work",
					dir: "/Users/test/.dure/accounts/claude-work",
				},
			],
			activeAccounts: { claude: "acc-work" },
		});
		useRecentUsageMock.mockReturnValue({
			u5: {
				claude: emptyUsage(),
				codex: emptyUsage(),
				codexAccounts: [],
				claudeLogins: [
					servedLogin("acc-work", {
						capturedAt: nowSec - 60,
						source: "check",
						weekly: { usedPercent: 31, resetsAt: nowSec + 3 * 86_400 },
						modelWeekly: [
							{ model: "Fable 5.1", usedPercent: 100, resetsAt: nowSec + 2 * 86_400 },
						],
					}),
				],
			},
			u24: null,
			collector: null,
			setCollector: vi.fn(),
		});

		render(<AccountsPage />);
		const claudeSection = screen.getByText(PROVIDERS.claude.label).closest("section");
		const separate = (claudeSection as HTMLElement).querySelectorAll(
			'[data-slot="account-usage-separate-limit"]',
		);
		expect(separate).toHaveLength(1);
		expect(separate[0]?.textContent).toContain("Fable 5.1");
		expect(separate[0]?.textContent).toContain("100%");
		expect(within(claudeSection as HTMLElement).getByText("31%")).toBeTruthy();
	});

	it("says when an expired login's windows reset and since when its usage was not checked", async () => {
		const nowSec = Math.floor(Date.now() / 1000);
		const capturedAt = nowSec - 5 * 86_400;
		const resetAt = nowSec - 7_200;
		useStore.setState({
			accounts: [
				{
					id: "acc-idle",
					provider: "claude",
					name: "idle",
					dir: "/Users/test/.dure/accounts/claude-idle",
				},
			],
			activeAccounts: {},
		});
		useRecentUsageMock.mockReturnValue({
			u5: {
				claude: emptyUsage(),
				codex: emptyUsage(),
				codexAccounts: [],
				claudeLogins: [
					servedLogin("acc-idle", {
						capturedAt,
						source: "check",
						resetWindows: [
							{ kind: "weekly", resetAt },
							{ kind: "modelWeekly", name: "Fable 5.1", resetAt },
						],
						lastCheck: { checkedAt: nowSec - 60, error: "claude_usage_login_expired" },
					}),
				],
			},
			u24: null,
			collector: null,
			setCollector: vi.fn(),
		});

		render(<AccountsPage />);
		const at = (sec: number) => momentLabel(sec * 1000, Date.now());
		const row = screen.getByText("idle").closest('[role="radio"]') as HTMLElement;
		// The weekly windows reset together, so one line says when.
		expect(
			row.querySelector('[data-slot="account-usage-summary"]')?.textContent,
		).toBe(t("usage.reset.weeklyLimitsAt", { time: at(resetAt) }));
		expect(row.querySelector('[data-slot="account-usage-separate-limit"]')).toBeNull();
		expect(row.textContent).not.toContain("%");
		expect(row.textContent).not.toContain(t("usage.status.noneObserved"));
		expect(
			(await within(row).findByText(
				t("usage.account.notCheckedSince", { time: at(capturedAt) }),
			)).dataset.slot,
		).toBe("account-usage-note");
		// What renews it is said once, as the note's tooltip.
		expect(row.textContent).not.toContain(t("usage.account.notCheckedHint"));
	});

	it("계정 추가를 누르면 이름 입력이 같은 섹션에서 열린다", () => {
		render(<AccountsPage />);
		const [first] = screen.getAllByRole("button", { name: /계정 추가/ });
		expect(screen.queryByPlaceholderText(/계정 이름/)).toBeNull();
		fireEvent.click(first);
		expect(screen.getByPlaceholderText(/계정 이름/)).toBeTruthy();
		fireEvent.click(first);
		expect(screen.queryByPlaceholderText(/계정 이름/)).toBeNull();
	});

	it("복구 요청은 기존 프로필을 보존하고 대체 계정 폼을 미리 연다", () => {
		const provider = accountProviders()[0];
		render(
			<AccountsPage
				recovery={{
					kind: "create_replacement_profile",
					accountId: "account-1",
					provider,
					accountName: "work",
					profileDirectory: "/tmp/work",
					suggestedName: "work-new",
					errorCode: "credential_directory_untrusted",
				}}
			/>,
		);

		expect(screen.getByRole("alert").textContent).toContain(
			"기존 프로필은 변경하지 않았습니다",
		);
		const input = screen.getByDisplayValue("work-new");
		expect(input.closest("section")?.textContent).toContain(
			PROVIDERS[provider].label,
		);
	});

	it("says why a sign-in could not open, and keeps the account to sign in later", async () => {
		openStartSignIn.mockRejectedValueOnce(new Error("no terminal"));
		render(<AccountsPage />);
		submitFirstProvider();
		await waitFor(() =>
			expect(showErrorToast).toHaveBeenCalledExactlyOnceWith(
				t("terminal.failure.create", { detail: "no terminal" }),
			),
		);
		expect(screen.queryByRole("dialog")).toBeNull();
		expect(screen.queryByPlaceholderText(/계정 이름/)).toBeNull();
		expect(useStore.getState().accounts).toHaveLength(1);
	});

	// create_account_dir는 같은 이름에 같은 디렉터리를 되돌려 준다 — 두 번 통과하면
	// 같은 자격 증명을 가리키는 계정이 둘 생긴다.
	it("왕복이 끝나기 전 재제출을 막는다", async () => {
		type Directory = Awaited<ReturnType<typeof createAccountDir>>;
		let release = (_: Directory) => {};
		createAccountDirMock.mockReturnValue(
			new Promise<Directory>((resolve) => {
				release = resolve;
			}),
		);
		render(<AccountsPage />);
		submitFirstProvider();

		fireEvent.click(screen.getByRole("button", { name: "추가" }));
		await waitFor(() => expect(createAccountDirMock).toHaveBeenCalledTimes(1));

		release({ dir: "/tmp/claude-work", created: true });
		await waitFor(() => expect(useStore.getState().accounts).toHaveLength(1));
		expect(createAccountDirMock).toHaveBeenCalledTimes(1);
	});

	it("이름 입력의 Escape는 폼만 닫고 위로 새지 않는다", () => {
		render(<AccountsPage />);
		fireEvent.click(screen.getAllByRole("button", { name: /계정 추가/ })[0]);
		const input = screen.getByPlaceholderText(/계정 이름/);
		const seenAtRoot = vi.fn();
		document.addEventListener("keydown", seenAtRoot);
		fireEvent.keyDown(input, { key: "Escape" });
		document.removeEventListener("keydown", seenAtRoot);

		expect(screen.queryByPlaceholderText(/계정 이름/)).toBeNull();
		expect(seenAtRoot).not.toHaveBeenCalled();
	});

	// WKWebView는 한글 조합을 확정하는 Enter도 keydown "Enter"로 보낸다.
	it("IME 조합을 확정하는 Enter로는 제출하지 않는다", async () => {
		render(<AccountsPage />);
		fireEvent.click(screen.getAllByRole("button", { name: /계정 추가/ })[0]);
		const input = screen.getByPlaceholderText(/계정 이름/);
		fireEvent.change(input, { target: { value: "회사" } });
		fireEvent.keyDown(input, { key: "Enter", isComposing: true });
		expect(createAccountDirMock).not.toHaveBeenCalled();

		fireEvent.keyDown(input, { key: "Enter" });
		await waitFor(() => expect(createAccountDirMock).toHaveBeenCalledTimes(1));
		expect(preflightAccountProfileCreationMock).toHaveBeenCalledWith(
			accountProviders()[0],
		);
	});
});

describe("AccountsPage sign-in state", () => {
	// Every earlier render cached its logins' identities for 20 s.
	let hoursAhead = 0;
	let clock: { mockRestore(): void } | undefined;
	beforeEach(() => {
		hoursAhead += 1;
		clock = vi.spyOn(Date, "now").mockReturnValue(Date.now() + hoursAhead * 3_600_000);
	});
	afterEach(() => clock?.mockRestore());

	it("keeps the warning enabled when adding a removed Codex account with a retained folder", async () => {
		const dir = "/accounts/codex-kept";
		createAccountDirMock.mockResolvedValue({ dir, created: false });
		setInstalled(["codex"]);
		render(<AccountsPage />);
		const add = screen.getAllByRole("button", { name: t("settings.accounts.add") });
		fireEvent.click(add[listedAccountProviders().indexOf("codex")]);
		fireEvent.change(screen.getByPlaceholderText(/계정 이름/), { target: { value: "kept" } });
		fireEvent.click(screen.getByRole("button", { name: "추가" }));
		await waitFor(() => expect(openStartSignIn).toHaveBeenCalled());
		const { command } = openStartSignIn.mock.calls[0][0] as { command: string };
		expect(command).toContain(dir);
		expect(command).not.toContain("DURE_CODEX_FIRST_LOGIN");
	});

	it("starts a new Codex account without a cancellation warning", async () => {
		createAccountDirMock.mockResolvedValue({ dir: "/accounts/codex-new", created: true });
		setInstalled(["codex"]);
		render(<AccountsPage />);
		const add = screen.getAllByRole("button", { name: t("settings.accounts.add") });
		fireEvent.click(add[listedAccountProviders().indexOf("codex")]);
		fireEvent.change(screen.getByPlaceholderText(/계정 이름/), { target: { value: "new" } });
		fireEvent.click(screen.getByRole("button", { name: "추가" }));
		await waitFor(() => expect(openStartSignIn).toHaveBeenCalled());
		expect(openStartSignIn.mock.calls[0][0]).toMatchObject({ command: expect.stringContaining("DURE_CODEX_FIRST_LOGIN=1") });
		expect(codexSignInWarning).not.toHaveBeenCalledWith("/accounts/codex-new");
		expect(screen.queryByText(t("agents.signIn.codexKeyring", { store: t("agents.signIn.systemKeyring") }))).toBeNull();
		expect(screen.queryByText(t("agents.signIn.codexAuto", { store: t("agents.signIn.systemKeyring") }))).toBeNull();
		expect(screen.queryByText(/If you start signing in again and don't finish/)).toBeNull();
	});

	it.each([
		["linux", "keyring", "the system keyring"],
		["macos", "keyring", "Keychain"],
		["windows", "auto", "Windows Credential Manager"],
		["linux", null, ""],
	] as const)("warns before signing in again on %s with %s", async (platform, store, name) => {
		setDesktopPlatform(platform);
		setLang("en");
		const dir = "/accounts/codex-work";
		try {
			useStore.setState({ accounts: [{ id: "work", provider: "codex", name: "Work", dir }] });
			signOut(`codex|${dir}`);
			vi.mocked(codexSignInWarning).mockImplementation(async (home) => home === dir ? store : null);
			render(<AccountsPage />);
			const button = await screen.findByRole("button", { name: signInTitle("codex", "Work") });
			expect(button.textContent).toBe("Sign in");
			await waitFor(() => expect(codexSignInWarning).toHaveBeenCalledWith(dir));
			if (store) {
				const text = store === "auto"
					? `Codex may keep this login in ${name}. If you start signing in again and don't finish, the account may be signed out.`
					: `Codex keeps this login in ${name}. If you start signing in again and don't finish, the account is signed out.`;
				expect(await screen.findByText(text)).toBeTruthy();
			} else expect(screen.queryByText(/If you start signing in again and don't finish/)).toBeNull();
			expect(openStartSignIn).not.toHaveBeenCalled();
		} finally {
			setLang("ko");
			vi.mocked(codexSignInWarning).mockResolvedValue(null);
		}
	});

	it.each(["keyring", "auto"] as const)("reserves space only for a home that last reported %s", async (mode) => {
		const dir = `/accounts/codex-reserve-${mode}`;
		setDesktopPlatform("linux");
		useStore.setState({ accounts: [
			{ id: "stored", provider: "codex", name: "Stored", dir },
			{ id: "file", provider: "codex", name: "File", dir: "/accounts/codex-file" },
		] });
		const warning = vi.mocked(codexSignInWarning);
		warning.mockImplementation(async (home) => home === dir ? mode : null);
		const space = (name: RegExp) => screen.getByRole("radio", { name }).querySelector("[data-reserve]");
		const store = t("agents.signIn.systemKeyring");
		const text = t(mode === "keyring" ? "agents.signIn.codexKeyring" : "agents.signIn.codexAuto", { store });
		try {
			const first = render(<AccountsPage />);
			expect(space(/Stored/)).toBeNull();
			expect(space(/File/)).toBeNull();
			expect(await screen.findByText(text)).toBeTruthy();
			expect(space(/Stored/)).toBeNull();
			expect(space(/File/)).toBeNull();
			first.unmount();

			const next = render(<AccountsPage />);
			expect(space(/File/)).toBeNull();
			const reserved = space(/Stored/);
			expect(reserved?.getAttribute("data-reserve")).toBe(text);
			expect(reserved?.getAttribute("aria-hidden")).toBe("true");
			expect(screen.queryByText(text)).toBeNull();
			expect((await screen.findByText(text)).parentElement).toBe(reserved);
			expect(reserved?.getAttribute("aria-hidden")).toBe("false");
			expect(space(/Stored/)).toBeNull();
			expect(space(/File/)).toBeNull();
			next.unmount();

			warning.mockResolvedValue(null);
			const changed = render(<AccountsPage />);
			expect(space(/Stored/)).toBeTruthy();
			await waitFor(() => expect(space(/Stored/)).toBeNull());
			changed.unmount();
			render(<AccountsPage />);
			expect(space(/Stored/)).toBeNull();
		} finally {
			warning.mockResolvedValue(null);
		}
	});

	it.each(["identity", "warning"])("keeps the first address slot when the %s arrives first", async (first) => {
		const dir = `/accounts/codex-cold-${first}`;
		useStore.setState({ accounts: [{ id: "cold", provider: "codex", name: "Cold", dir }] });
		let identify!: (identity: AccountLoginIdentity) => void;
		let warn!: (mode: "keyring") => void;
		const identity = new Promise<AccountLoginIdentity>((resolve) => { identify = resolve; });
		const warning = new Promise<"keyring">((resolve) => { warn = resolve; });
		accountLoginIdentityMock.mockImplementation(async (_, home) => home === dir ? identity : login("authenticated"));
		vi.mocked(codexSignInWarning).mockImplementation(async (home) => home === dir ? warning : null);
		setDesktopPlatform("linux");
		try {
			render(<AccountsPage />);
			const row = screen.getByRole("radio", { name: /Cold/ });
			const text = t("agents.signIn.codexKeyring", { store: t("agents.signIn.systemKeyring") });
			expect(row.textContent).toContain("\u00a0");
			const readIdentity = () => identify(login("unknown"));
			const readWarning = () => warn("keyring");
			await act(first === "identity" ? readIdentity : readWarning);
			expect(row.textContent).toContain("\u00a0");
			expect(within(row).queryByText(text)).toBeNull();
			await act(first === "identity" ? readWarning : readIdentity);
			expect(within(row).getByText(text)).toBeTruthy();
			expect(row.textContent).not.toContain("\u00a0");
		} finally {
			vi.mocked(codexSignInWarning).mockResolvedValue(null);
		}
	});

	it.each(["Cancel", "Escape"])("returns focus to the account menu after %s", async (dismiss) => {
		const dir = "/accounts/codex-focus";
		useStore.setState({ accounts: [
			{ id: "other", provider: "codex", name: "Other", dir: "/accounts/codex-other" },
			{ id: "focus", provider: "codex", name: "Studio", dir },
		] });
		vi.mocked(codexSignInWarning).mockImplementation(async (home) => home === dir ? "auto" : null);
		setLang("en");
		try {
			render(<AccountsPage />);
			const row = within(screen.getByRole("radio", { name: /Studio/ }));
			await row.findByText(/Codex may keep this login/);
			const trigger = row.getByTitle(t("settings.accounts.actionsMenu"));
			fireEvent.pointerDown(trigger, { button: 0, ctrlKey: false });
			fireEvent.click(await screen.findByRole("menuitem", { name: "Sign in again" }));
			const dialog = await screen.findByRole("alertdialog");
			if (dismiss === "Escape") fireEvent.keyDown(dialog, { key: "Escape" });
			else fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
			await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
			await waitFor(() => expect(document.activeElement === trigger).toBe(true));
			expect(openStartSignIn).not.toHaveBeenCalled();
		} finally {
			setLang("ko");
			vi.mocked(codexSignInWarning).mockResolvedValue(null);
		}
	});

	it("leaves no address placeholder above a warning when the identity lookup fails", async () => {
		const dir = "/accounts/codex-no-address";
		useStore.setState({ accounts: [{ id: "studio", provider: "codex", name: "Studio", dir }] });
		accountLoginIdentityMock.mockRejectedValue(new Error("Identity unavailable"));
		vi.mocked(codexSignInWarning).mockImplementation(async (home) => home === dir ? "keyring" : null);
		setDesktopPlatform("linux");
		try {
			render(<AccountsPage />);
			const row = screen.getByRole("radio", { name: /Studio/ });
			await within(row).findByText(t("agents.signIn.codexKeyring", { store: t("agents.signIn.systemKeyring") }));
			expect(row.textContent).not.toContain("\u00a0");
		} finally {
			vi.mocked(codexSignInWarning).mockResolvedValue(null);
		}
	});

	it.each(["unknown", "authenticated"] as const)("shows the keyring note without prompting an %s login", async (status) => {
		const dir = "/accounts/codex-kept";
		setDesktopPlatform("linux");
		useStore.setState({ accounts: [{ id: "kept", provider: "codex", name: "Kept", dir }] });
		accountLoginIdentityMock.mockResolvedValue(login(status));
		vi.mocked(codexSignInWarning).mockImplementation(async (home) => home === dir ? "keyring" : null);
		try {
			render(<AccountsPage />);
			const account = screen.getByRole("radio", { name: /Kept/ });
			const row = within(account);
			const store = t("agents.signIn.systemKeyring");
			const text = t("agents.signIn.codexKeyring", { store });
			const line = await row.findByText(text);
			expect(line.parentElement?.getAttribute("aria-hidden")).toBe("false");
			expect(row.queryByText(t("agents.status.signedOut"))).toBeNull();
			expect(row.queryByText(t("settings.accounts.activeSignedOut"))).toBeNull();
			expect(row.queryByRole("button", { name: signInTitle("codex", "Kept") })).toBeNull();
			expect(openStartSignIn).not.toHaveBeenCalled();
			const chooseAgain = async () => {
				fireEvent.pointerDown(row.getByTitle(t("settings.accounts.actionsMenu")), { button: 0, ctrlKey: false });
				const items = within(await screen.findByRole("menu")).getAllByRole("menuitem");
				expect(items.map((item) => item.textContent)).toEqual([
					t("settings.storage.revealInFolder"),
					t("settings.accounts.rename"),
					t("settings.accounts.openAccountPage"),
					"다시 로그인",
					t("settings.accounts.removeFromApp"),
				]);
				expect(items[3].querySelector("svg")).toBeTruthy();
				fireEvent.click(items[3]);
				return within(await screen.findByRole("alertdialog"));
			};
			const question = await chooseAgain();
			expect(question.getByRole("heading", { name: "‘Kept’에 다시 로그인할까요?" })).toBeTruthy();
			expect(question.getByText(text)).toBeTruthy();
			const cancel = question.getByRole("button", { name: t("common.cancel") });
			expect(document.activeElement).toBe(cancel);
			fireEvent.click(cancel);
			expect(screen.queryByRole("alertdialog")).toBeNull();
			expect(openStartSignIn).not.toHaveBeenCalled();
			const retry = await chooseAgain();
			fireEvent.click(retry.getByRole("button", { name: "다시 로그인" }));
			await waitFor(() => expect(openStartSignIn).toHaveBeenCalledExactlyOnceWith({
				kind: "command", command: expect.stringContaining(dir),
			}));
		} finally {
			vi.mocked(codexSignInWarning).mockResolvedValue(null);
		}
	});

	it("keeps the default Codex login reachable without calling it signed out", async () => {
		accountLoginIdentityMock.mockResolvedValue(login("unknown"));
		vi.mocked(codexSignInWarning).mockResolvedValue("auto");
		setDesktopPlatform("linux");
		try {
			render(<AccountsPage />);
			const text = t("agents.signIn.codexAuto", { store: t("agents.signIn.systemKeyring") });
			expect(await screen.findByText(text)).toBeTruthy();
			expect(screen.queryByText(t("settings.accounts.activeSignedOut"))).toBeNull();
			fireEvent.pointerDown(screen.getByTitle(t("settings.accounts.actionsMenu")), { button: 0, ctrlKey: false });
			fireEvent.click(await screen.findByRole("menuitem", { name: "다시 로그인" }));
			const question = within(await screen.findByRole("alertdialog"));
			const name = t("common.systemDefault");
			expect(question.getByRole("heading", { name: `‘${name}’에 다시 로그인할까요?` })).toBeTruthy();
			expect(question.getByText(text)).toBeTruthy();
			expect(document.activeElement).toBe(question.getByRole("button", { name: t("common.cancel") }));
			expect(openStartSignIn).not.toHaveBeenCalled();
			fireEvent.click(question.getByRole("button", { name: "다시 로그인" }));
			await waitFor(() => expect(openStartSignIn).toHaveBeenCalledExactlyOnceWith({
				kind: "command", command: providerLoginCmd("codex"),
			}));
		} finally {
			vi.mocked(codexSignInWarning).mockResolvedValue(null);
		}
	});

	it("starts an unknown file login directly once its setting is known", async () => {
		const dir = "/accounts/codex-file-only";
		useStore.setState({ accounts: [{ id: "local", provider: "codex", name: "Local", dir }] });
		accountLoginIdentityMock.mockResolvedValue(login("unknown"));
		let finish!: (mode: null) => void;
		const read = new Promise<null>((resolve) => { finish = resolve; });
		vi.mocked(codexSignInWarning).mockImplementation(async (home) => home === dir ? read : null);
		setLang("en");
		try {
			render(<AccountsPage />);
			const row = within(screen.getByRole("radio", { name: /Local/ }));
			fireEvent.pointerDown(row.getByTitle(t("settings.accounts.actionsMenu")), { button: 0, ctrlKey: false });
			await screen.findByRole("menu");
			expect(screen.queryByRole("menuitem", { name: "Sign in again" })).toBeNull();
			finish(null);
			fireEvent.click(await screen.findByRole("menuitem", { name: "Sign in again" }));
			expect(screen.queryByRole("alertdialog")).toBeNull();
			await waitFor(() => expect(openStartSignIn).toHaveBeenCalledExactlyOnceWith({
				kind: "command", command: expect.stringContaining(dir),
			}));
		} finally {
			setLang("ko");
			vi.mocked(codexSignInWarning).mockResolvedValue(null);
		}
	});

	it("offers a sign-in for an account its provider holds no login for (#1293)", async () => {
		const lapsed: AccountProfile = {
			id: "acc-lapsed",
			provider: "claude",
			name: "lapsed",
			dir: "/tmp/claude-lapsed",
		};
		useStore.setState({
			accounts: [
				lapsed,
				{ id: "acc-current", provider: "claude", name: "current", dir: "/tmp/claude-current" },
			],
		});
		signOut(`claude|${lapsed.dir}`);
		render(<AccountsPage />);
		const signIn = await screen.findByRole("button", {
			name: signInTitle("claude", "lapsed"),
		});
		expect(screen.getAllByText(t("agents.status.signedOut"))).toHaveLength(1);
		expect(screen.queryByText(t("settings.accounts.activeSignedOut"))).toBeNull();
		expect(
			screen.queryByRole("button", {
				name: signInTitle("claude", "current"),
			}),
		).toBeNull();
		fireEvent.click(signIn);
		expect(openStartSignIn).toHaveBeenCalledExactlyOnceWith({
			kind: "command",
			command: providerLoginCmd("claude", lapsed),
		});
		expect(screen.getByRole("dialog", { name: signInTitle("claude", "lapsed") })).toBeTruthy();
		// The sign-in is not a click on the row, which would switch accounts.
		expect(useStore.getState().activeAccounts.claude).toBeUndefined();
	});

	// #2658: the provider refused a login whose file is still there.
	it("drops an open sign-in question for good once the account is signed out", async () => {
		const dir = "/accounts/codex-dropped";
		useStore.setState({ accounts: [{ id: "dropped", provider: "codex", name: "Dropped", dir }] });
		vi.mocked(codexSignInWarning).mockImplementation(async (home) => home === dir ? "keyring" : null);
		const observed = (signedIn: boolean) => useBackendLoginRegistriesMock.mockReturnValue(new Map([["codex", {
			policy: null,
			profiles: [{ schemaVersion: 1, providerId: "codex", referenceId: "dropped", credentialGeneration: "generation-dropped" }],
			logins: new Map([["generation-dropped", { signedIn, usage: null }]]),
		}]]));
		observed(true);
		try {
			const page = render(<AccountsPage />);
			const row = within(screen.getByRole("radio", { name: /Dropped/ }));
			await waitFor(() => expect(codexSignInWarning).toHaveBeenCalledWith(dir));
			fireEvent.pointerDown(row.getByTitle(t("settings.accounts.actionsMenu")), { button: 0, ctrlKey: false });
			fireEvent.click(await screen.findByRole("menuitem", { name: t("agents.signIn.again") }));
			expect(await screen.findByRole("alertdialog")).toBeTruthy();
			observed(false);
			page.rerender(<AccountsPage />);
			await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
			observed(true);
			page.rerender(<AccountsPage />);
			expect(screen.queryByRole("alertdialog")).toBeNull();
		} finally {
			vi.mocked(codexSignInWarning).mockResolvedValue(null);
		}
	});

	it("reads a login its backend found signed out as signed out, though its file is there", async () => {
		const refused: AccountProfile = {
			id: "acc-refused",
			provider: "codex",
			name: "refused",
			dir: "/tmp/codex-refused",
		};
		useStore.setState({
			accounts: [
				refused,
				{ id: "acc-unchecked", provider: "codex", name: "unchecked", dir: "/tmp/codex-unchecked" },
			],
			activeAccounts: { codex: refused.id },
		});
		accountLoginIdentityMock.mockResolvedValue({
			status: "authenticated",
			email: "me@example.com",
			plan: "pro",
		});
		const registered = (referenceId: string) => ({
			schemaVersion: 1,
			providerId: "codex",
			referenceId,
			credentialGeneration: `generation-${referenceId}`,
		});
		useBackendLoginRegistriesMock.mockReturnValue(
			new Map([
				[
					"codex",
					{
						policy: null,
						profiles: [registered(refused.id), registered("acc-unchecked")],
						// Nobody could check the other login: it says nothing either way.
						logins: new Map([
							[`generation-${refused.id}`, { signedIn: false, usage: null }],
							["generation-acc-unchecked", { signedIn: null, usage: null }],
						]),
					},
				],
			]),
		);
		render(<AccountsPage />);
		// This computer's backend observes every account provider's logins.
		expect(useBackendLoginRegistriesMock).toHaveBeenCalledWith(
			"local",
			accountProviders(),
			{ open: true, observe: true },
		);
		const signIn = await screen.findByRole("button", {
			name: signInTitle("codex", "refused"),
		});
		expect(signIn).toBeTruthy();
		// It is the active login, so the row says what that costs.
		expect(screen.getByText(t("settings.accounts.activeSignedOut"))).toBeTruthy();
		const unchecked = screen.getByText("unchecked").closest('[role="radio"]') as HTMLElement;
		expect(await within(unchecked).findByText("me@example.com · pro")).toBeTruthy();
		expect(
			screen.queryByRole("button", {
				name: signInTitle("codex", "unchecked"),
			}),
		).toBeNull();
	});

	it("warns that new agents use the active login when it is signed out", async () => {
		signOut("codex|");
		render(<AccountsPage />);
		const name = t("common.systemDefault");
		const signIn = await screen.findByRole("button", {
			name: signInTitle("codex", name),
		});
		// Before any account is added, the default login is the active one.
		expect(screen.getByText(t("settings.accounts.activeSignedOut"))).toBeTruthy();
		expect(screen.queryByText(t("agents.status.signedOut"))).toBeNull();
		fireEvent.click(signIn);
		expect(openStartSignIn).toHaveBeenCalledExactlyOnceWith({
			kind: "command",
			command: providerLoginCmd("codex"),
		});
	});
});

describe("AccountsPage account rows", () => {
	it("shows email and plan on one line and keeps the profile folder in the menu", async () => {
		const dir = "/tmp/claude-identity-row";
		useStore.setState({
			accounts: [{ id: "acc-identity", provider: "claude", name: "identity", dir }],
		});
		accountLoginIdentityMock.mockImplementation(async (_provider, requested) =>
			requested === dir
				? { status: "authenticated", email: "row@example.com", plan: "Max" }
				: login("authenticated"),
		);
		render(<AccountsPage />);
		expect(await screen.findByText("row@example.com · Max")).toBeTruthy();
		expect(screen.queryByText(dir)).toBeNull();
		fireEvent.pointerDown(screen.getByTitle(t("settings.accounts.actionsMenu")), {
			button: 0,
			ctrlKey: false,
		});
		expect(await screen.findByText(dir)).toBeTruthy();
		fireEvent.click(screen.getByRole("menuitem", { name: t("settings.storage.revealInFolder") }));
		expect(revealItemInDir).toHaveBeenCalledWith(dir);
	});

	it("renames through the account owner and says why a name was refused (#2659)", async () => {
		useStore.setState({
			accounts: [
				{ id: "acc-work", provider: "claude", name: "Work", dir: "/tmp/claude-work" },
				{ id: "acc-home", provider: "claude", name: "Home", dir: "/tmp/claude-home" },
			],
		});
		renameAccountMock.mockResolvedValueOnce("taken");
		render(<AccountsPage />);
		const [workMenu] = screen.getAllByTitle(t("settings.accounts.actionsMenu"));
		fireEvent.pointerDown(workMenu, { button: 0, ctrlKey: false });
		fireEvent.click(
			await screen.findByRole("menuitem", { name: t("settings.accounts.rename") }),
		);
		const input = await screen.findByDisplayValue("Work");
		fireEvent.change(input, { target: { value: "home" } });
		fireEvent.keyDown(input, { key: "Enter" });
		expect(renameAccountMock).toHaveBeenCalledWith("acc-work", "home");
		expect(
			await screen.findByText(
				t("settings.accounts.nameTaken", {
					provider: PROVIDERS.claude.label,
					name: "home",
				}),
			),
		).toBeTruthy();
	});

	// An account in this computer's automatic recovery, as the registry read it.
	const inRecovery = () => {
		const profile = {
			schemaVersion: 1 as const,
			providerId: "claude",
			referenceId: "acc-work",
			credentialGeneration: "credential-v1-work",
		};
		const policy = {
			schemaVersion: 1 as const,
			providerId: "claude",
			revision: 3,
			enabled: true,
			accounts: [{ profile, name: "Office" }],
			continueAfterReset: false,
			groups: [],
			activatedAtMs: 1,
			updatedAtMs: 1,
		};
		const registry = [{ providerId: "claude", agentRan: null, profiles: [profile], policy }];
		useRegisteredAccountSyncMock.mockReturnValue(registry);
		recoveryGet.mockResolvedValue({ ...registry[0], routeAuthority: "route" });
		return registry;
	};
	const confirmRemoval = async () => {
		const [menu] = screen.getAllByTitle(t("settings.accounts.actionsMenu"));
		fireEvent.pointerDown(menu, { button: 0, ctrlKey: false });
		fireEvent.click(
			await screen.findByRole("menuitem", { name: t("settings.accounts.removeFromApp") }),
		);
		const question = `${t("settings.accounts.removeConfirm", { name: "Office" })} ${t("settings.accounts.removeLeavesRecovery")}`;
		// With the added sentence the question no longer fits two lines, so it shows whole.
		expect((await screen.findByText(question)).className).not.toContain("line-clamp");
		expect(forgetAccountNameMock).not.toHaveBeenCalled();
		fireEvent.click(
			await screen.findByRole("button", { name: t("settings.accounts.removeConfirmLabel") }),
		);
	};

	it("removes an account from the app with its place in automatic recovery and its name (#2659)", async () => {
		useStore.setState({
			accounts: [{ id: "acc-work", provider: "claude", name: "Office", dir: "/tmp/claude-work" }],
		});
		const registry = inRecovery();
		let written: (policy: unknown) => void = () => {};
		recoveryPut.mockReturnValue(new Promise((resolve) => (written = resolve)));
		render(<AccountsPage />);
		await confirmRemoval();
		// The row waits for the backend and says so: neither confirmed twice nor dismissed.
		const remove = screen.getByRole("button", {
			name: t("common.removing"),
		}) as HTMLButtonElement;
		expect(remove.disabled).toBe(true);
		fireEvent.keyDown(remove, { key: "Escape" });
		await waitFor(() => expect(recoveryPut).toHaveBeenCalled());
		expect(screen.getByRole("alertdialog")).toBeTruthy();
		expect(useStore.getState().accounts).toHaveLength(1);
		written({});
		await waitFor(() => expect(useStore.getState().accounts).toEqual([]));
		expect(screen.queryByRole("alertdialog")).toBeNull();
		expect(recoveryPut).toHaveBeenCalledWith(
			expect.objectContaining({ providerId: "claude", expectedRevision: 3, enabled: true, accounts: [] }),
			"route",
		);
		expect(forgetAccountNameMock).toHaveBeenCalledWith(
			expect.objectContaining({ id: "acc-work", provider: "claude" }),
			registry,
		);
	});

	it("asks to remove an account outside automatic recovery without a word about it (#2659)", async () => {
		useStore.setState({
			accounts: [{ id: "acc-work", provider: "claude", name: "Office", dir: "/tmp/claude-work" }],
		});
		useRegisteredAccountSyncMock.mockReturnValue([
			{ providerId: "claude", agentRan: null, profiles: [] },
		]);
		render(<AccountsPage />);
		const [menu] = screen.getAllByTitle(t("settings.accounts.actionsMenu"));
		fireEvent.pointerDown(menu, { button: 0, ctrlKey: false });
		fireEvent.click(
			await screen.findByRole("menuitem", { name: t("settings.accounts.removeFromApp") }),
		);
		expect(
			(await screen.findByText(t("settings.accounts.removeConfirm", { name: "Office" })))
				.className,
		).toContain("line-clamp-2");
	});

	it("keeps an account whose place in automatic recovery couldn't be given up, and says why (#2659)", async () => {
		useStore.setState({
			accounts: [{ id: "acc-work", provider: "claude", name: "Office", dir: "/tmp/claude-work" }],
		});
		inRecovery();
		recoveryPut.mockRejectedValue(new Error("revision changed"));
		render(<AccountsPage />);
		await confirmRemoval();
		const kept = t("settings.accounts.removeKeptInRecovery", { name: "Office" });
		expect(await screen.findByText(kept)).toBeTruthy();
		expect(useStore.getState().accounts).toHaveLength(1);
		expect(forgetAccountNameMock).not.toHaveBeenCalled();
		// Tried again and given up this time, the account leaves and the message with it.
		recoveryPut.mockResolvedValue({});
		await confirmRemoval();
		await waitFor(() => expect(useStore.getState().accounts).toEqual([]));
		expect(screen.queryByText(kept)).toBeNull();
	});

	it("never adds a second account of a provider under a name one has, in any case (#2659)", async () => {
		const [provider] = accountProviders();
		useStore.setState({
			accounts: [{ id: "acc-work", provider, name: "Work", dir: `/tmp/${provider}-work` }],
		});
		render(<AccountsPage />);
		submitFirstProvider("work");
		expect(
			await screen.findByText(
				t("settings.accounts.nameTaken", {
					provider: PROVIDERS[provider].label,
					name: "work",
				}),
			),
		).toBeTruthy();
		expect(createAccountDirMock).not.toHaveBeenCalled();
		expect(useStore.getState().accounts).toHaveLength(1);
	});

	it("lists a login registered from the CLI without offering to remove it", async () => {
		const dir = "/Users/test/.dure/accounts/claude-cli";
		useStore.setState({
			accounts: [
				{ id: "acc-app", provider: "claude", name: "app", dir: "/Users/test/.dure/accounts/claude-app" },
				// What the registry sync adds for `dure accounts register claude --dir claude-cli`.
				{ id: "claude-cli", provider: "claude", name: "cli", dir },
			],
		});
		render(<AccountsPage />);
		expect(useRegisteredAccountSyncMock).toHaveBeenCalled();
		const menus = screen.getAllByTitle(t("settings.accounts.actionsMenu"));
		expect(menus).toHaveLength(2);
		const removable = async (menu: HTMLElement) => {
			fireEvent.pointerDown(menu, { button: 0, ctrlKey: false });
			await screen.findByRole("menuitem", { name: t("settings.storage.revealInFolder") });
			const found = screen.queryByRole("menuitem", { name: t("settings.accounts.removeFromApp") });
			fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
			await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
			return found !== null;
		};
		expect(await removable(menus[0])).toBe(true);
		// The registry still lists it, so a removal would come back.
		expect(await removable(menus[1])).toBe(false);
		cleanup();
		// Once the registry no longer lists it, the app can remove it.
		useRegisteredAccountSyncMock.mockReturnValue([
			{ providerId: "claude", agentRan: null, profiles: [] },
		]);
		render(<AccountsPage />);
		const [, cli] = screen.getAllByTitle(t("settings.accounts.actionsMenu"));
		expect(await removable(cli)).toBe(true);
	});
});

describe("AccountsPage 제공업체 열거", () => {
	// 계정 분리를 지원하는 셋(= core 셋)만 싣던 시절에는 설치해 둔 나머지가 이
	// 화면에서 아예 사라져 "인식이 안 된다"로 읽혔다.
	it("설치가 감지된 제공업체를 계정 지원 여부와 무관하게 싣는다", () => {
		setInstalled(["gemini", "opencode"]);
		render(<AccountsPage />);
		for (const provider of [...listedAccountProviders(), "gemini", "opencode"] as Provider[]) {
			expect(screen.getByText(PROVIDERS[provider].label)).toBeTruthy();
		}
		// 설치가 감지되지 않은 비-core 제공업체는 싣지 않는다.
		expect(screen.queryByText(PROVIDERS.cursor.label)).toBeNull();
	});

	it("계정 분리를 지원하지 않는 제공업체는 버튼 대신 시스템 기본값 알약만 준다", () => {
		setInstalled(["gemini"]);
		render(<AccountsPage />);
		const section = screen.getByText(PROVIDERS.gemini.label).closest("section");
		expect(section).toBeTruthy();
		const scope = within(section as HTMLElement);
		expect(scope.queryByRole("button", { name: /계정 추가/ })).toBeNull();
		expect(scope.getByText("시스템 기본값")).toBeTruthy();
		// 고를 계정이 없으므로 활성 배지가 달린 계정 카드도 그리지 않는다.
		expect(scope.queryByText("활성")).toBeNull();
	});

	// 이 화면은 이제 useAvailableProviders가 열거 권위다. 계정을 가질 수 있는
	// 제공업체가 그 결과에서 빠지면, 이름 변경·전환·제거가 가능한 유일한 화면에서
	// 사라지면서 store와 실행 명령에는 살아 있는 계정이 생긴다.
	it("계정을 가질 수 있는 제공업체는 감지 결과가 비어도 열거된다", () => {
		setInstalled([]);
		const enumerated = availableProviders();
		for (const provider of accountProviders().filter((id) => PROVIDERS[id].core)) {
			expect(enumerated).toContain(provider);
		}
	});

	// A provider outside the core set (Antigravity) is listed by detection and
	// interface mode; once it has accounts the page keeps it, since only here
	// can they be renamed, switched or removed.
	it("keeps a provider that has accounts listed when it is not detected or offered", () => {
		if (!accountProviders().includes("antigravity")) return;
		setInstalled([]);
		expect(availableProviders()).not.toContain("antigravity");
		useStore.setState({
			accounts: [
				{ id: "acc-agy", provider: "antigravity", name: "work", dir: "/tmp/antigravity-work" },
			],
		});
		render(<AccountsPage />);
		const section = screen.getByText(PROVIDERS.antigravity.label).closest("section") as HTMLElement;
		expect(within(section).getByText("work")).toBeTruthy();
	});

	it("opens the native backend sign-in dialog when adding or signing in a local Antigravity account", async () => {
		if (!accountProviders().includes("antigravity")) return;
		setInstalled(["antigravity"]);
		let emitState: ((state: { kind: "waiting"; url: string; asksForCode: boolean } | { kind: "done"; name: string }) => void) | undefined;
		runBackendSignInMock.mockImplementation((_target, onState) => {
			emitState = onState;
			return { answer: vi.fn(async () => {}), cancel: vi.fn() };
		});
		createAccountDirMock.mockResolvedValueOnce({
			dir: "/tmp/antigravity-work",
			created: true,
		});
		render(<AccountsPage />);
		const section = screen.getByText(PROVIDERS.antigravity.label).closest("section") as HTMLElement;
		fireEvent.click(within(section).getByRole("button", { name: new RegExp(t("settings.accounts.add")) }));
		fireEvent.change(within(section).getByPlaceholderText(t("settings.accounts.namePlaceholder")), {
			target: { value: "work" },
		});
		fireEvent.click(within(section).getByRole("button", { name: t("common.add") }));

		const title = signInTitle("antigravity", "work");
		const dialog = await screen.findByRole("dialog", { name: title });
		expect(openStartSignIn).not.toHaveBeenCalled();
		expect(runBackendSignInMock).toHaveBeenCalledWith(
			{
				profileId: "local",
				provider: "antigravity",
				directory: "antigravity-work",
				again: true,
			},
			expect.any(Function),
		);

		const oauthUrl =
			"https://accounts.google.com/o/oauth2/auth?client_id=test&state=xyz";
		act(() => emitState?.({ kind: "waiting", url: oauthUrl, asksForCode: true }));
		expect(within(dialog).getByRole("button", { name: t("agents.signIn.openPage") })).toBeTruthy();
		expect(within(dialog).getByRole("button", { name: t("common.copyLink") })).toBeTruthy();
		expect(within(dialog).getByLabelText(t("agents.signIn.pasteCode"))).toBeTruthy();

		accountLoginIdentityMock.mockClear();
		act(() => emitState?.({ kind: "done", name: "work" }));
		fireEvent.click(within(dialog).getByRole("button", { name: t("common.done") }));
		await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
		await waitFor(() => expect(accountLoginIdentityMock).toHaveBeenCalled());
	});

	it("계정을 지원하는 제공업체는 같은 화면에서 버튼을 그대로 갖는다", () => {
		setInstalled(["gemini"]);
		render(<AccountsPage />);
		const section = screen
			.getByText(PROVIDERS[accountProviders()[0]].label)
			.closest("section") as HTMLElement;
		expect(within(section).getByRole("button", { name: /계정 추가/ })).toBeTruthy();
		expect(within(section).getByText("활성")).toBeTruthy();
	});
});
