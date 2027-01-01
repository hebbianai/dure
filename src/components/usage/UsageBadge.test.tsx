// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { providerLoginCmd } from "@/lib/agents/providers";
import type { AccountLoginUsage } from "@/lib/ipc";
import type { CodexAccountUsage } from "@/lib/usage/usageAccounts";
import { refreshProviderUsage } from "@/lib/usage/providerUsageRefresh";
import { usageDurationLabel } from "@/lib/usage/usageLabels";
import type { ProviderUsage } from "@/lib/usage/usageMeter";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import {
	type CodexCheck,
	codexLogin,
	servedLogin,
} from "@/test/loginUsageFixture";
import { type AccountProfile, PROVIDERS } from "@/types";

const usageRecentMock = vi.fn();
const usageRefreshMock = vi.fn();
const checkBehindMock = vi.fn();
const collectorStatusMock = vi.fn();
const collectorInstallMock = vi.fn();
const accountLoginIdentityMock = vi.fn();
const openStartSignIn = vi.fn(async (_action: unknown) => ({ sessionId: "shell-1", ownerId: "owner-1", close: async () => {} }));
const createAccountDirMock = vi.fn();
const accountPreflightMock = vi.fn();
const knownBackendLoginsMock = vi.fn();

vi.mock("@tauri-apps/plugin-dialog", () => ({ message: vi.fn() }));
vi.mock("@/lib/agents/backendLoginRegistry", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/agents/backendLoginRegistry")>()),
	useKnownBackendLogins: (...args: unknown[]) => knownBackendLoginsMock(...args),
}));
vi.mock("@/lib/ipc", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc")>()),
	createAccountDir: (...args: unknown[]) => createAccountDirMock(...args),
	usageRecent: (hours: number) => usageRecentMock(hours),
	usageRefresh: (provider: string) => usageRefreshMock(provider),
	claudeCollectorStatus: () => collectorStatusMock(),
	claudeCollectorInstall: () => collectorInstallMock(),
	accountUsageProfilesSync: () => Promise.resolve(),
	accountUsageCheckBehind: (provider: string) => checkBehindMock(provider),
	accountLoginIdentity: (...args: unknown[]) =>
		accountLoginIdentityMock(...args),
}));
vi.mock("@/lib/agents/accountProfilePreflight", () => ({
	preflightAccountProfileCreation: (...args: unknown[]) =>
		accountPreflightMock(...args),
}));

vi.mock("@/lib/work/startSignIn", () => ({
	openStartSignIn: (action: unknown) => openStartSignIn(action),
}));
vi.mock("@/components/terminal/TerminalView", () => ({ TerminalView: () => null }));

import { ProviderUsageDetail } from "@/components/usage/ProviderUsageDetail";
import { UsageBadge } from "@/components/usage/UsageBadge";
import {
	clearLoginIdentityCache,
	rereadLoginIdentity,
} from "@/lib/agents/loginIdentity";
import { agentAccount } from "@/lib/agents/providers";
import { t } from "@/lib/i18n";
import {
	resolveProjectAccountsRowState,
	savedEntryMatchesAccount,
} from "@/lib/settings/projectAccountsModel";
import { onOpenSettings } from "@/lib/settings/settingsBus";
import { momentLabel } from "@/lib/ui/moment";
import { useStore } from "@/store";

/** provider별 팝오버 트리거의 접근성 이름 (PROVIDERS 라벨 기준). */
const CLAUDE_METER = "Claude Code 사용량 상세 보기";
const CODEX_METER = "Codex 사용량 상세 보기";
const GROK_METER = t("usage.meter.viewDetails", { provider: "Grok Build" });
const ANTIGRAVITY_METER = t("usage.meter.viewDetails", { provider: "Antigravity" });

function meterRing(label: string): HTMLElement {
	const ring = screen
		.getByRole("button", { name: label })
		.querySelector<HTMLElement>('[data-slot="usage-meter-ring"]');
	expect(ring).not.toBeNull();
	return ring as HTMLElement;
}

async function openAccountMenu(provider: "Claude" | "Codex") {
	const trigger = await screen.findByRole("button", {
		name: `${provider} 계정 전환`,
	});
	fireEvent.pointerDown(trigger, { button: 0, ctrlKey: false });
}

function provider(over: Partial<ProviderUsage> = {}): ProviderUsage {
	return {
		input: 100,
		output: 50,
		cacheRead: 0,
		cacheWrite: 523_800,
		total: 523_950,
		usedPercent: null,
		usedPercentWeekly: null,
		resetsAt: null,
		weeklyResetsAt: null,
		rateLimits: [],
		...over,
	};
}

/** The default Claude login's 5-hour and weekly windows as its statusLine
 * read them, `capturedAt` seconds ago by default now: the report serves
 * Claude's limits per login, never on the provider's usage. */
interface ClaudeReading {
	usedPercent?: number;
	resetsAt?: number;
	usedPercentWeekly?: number;
	weeklyResetsAt?: number;
	capturedAt?: number;
}

function defaultClaudeLogin(reading: ClaudeReading): AccountLoginUsage[] {
	const { usedPercent, usedPercentWeekly } = reading;
	if (usedPercent == null && usedPercentWeekly == null) return [];
	return [
		servedLogin(null, {
			capturedAt: reading.capturedAt ?? Math.floor(Date.now() / 1000),
			source: "statusLine",
			fiveHour:
				usedPercent == null
					? null
					: { usedPercent, resetsAt: reading.resetsAt ?? null },
			weekly:
				usedPercentWeekly == null
					? null
					: {
							usedPercent: usedPercentWeekly,
							resetsAt: reading.weeklyResetsAt ?? null,
						},
		}),
	];
}

function mockUsage(
	claude: ClaudeReading,
	codex: Partial<ProviderUsage> = {},
	accounts: {
		claudeLogins?: AccountLoginUsage[];
		codexAccounts?: CodexAccountUsage[];
		codexChecks?: CodexCheck[];
		antigravityLogins?: AccountLoginUsage[];
		grokLogins?: AccountLoginUsage[];
	} = {},
) {
	usageRecentMock.mockResolvedValue({
		claude: provider(),
		codex: provider(codex),
		claudeLogins: accounts.claudeLogins ?? defaultClaudeLogin(claude),
		codexAccounts: accounts.codexAccounts ?? [],
		codexLogins: (accounts.codexChecks ?? []).map(codexLogin),
		antigravityLogins: accounts.antigravityLogins ?? [],
		grokLogins: accounts.grokLogins ?? [],
	});
}

/** 계정 목록·활성 지정을 시드한다 — dir은 `/accounts/<name>` 규칙을 따른다. */
function seedAccounts(
	accounts: Array<Omit<AccountProfile, "dir">>,
	activeAccounts: Partial<Record<AccountProfile["provider"], string>> = {},
) {
	useStore.setState({
		accounts: accounts.map((account) => ({
			...account,
			dir: `/accounts/${account.name}`,
		})),
		activeAccounts,
	});
}

beforeEach(() => {
	checkBehindMock.mockResolvedValue(false);
	createAccountDirMock.mockResolvedValue("/accounts/new-work");
	accountPreflightMock.mockResolvedValue(undefined);
	collectorStatusMock.mockResolvedValue("not_installed");
	knownBackendLoginsMock.mockReturnValue(undefined);
	accountLoginIdentityMock.mockResolvedValue({
		status: "authenticated",
		email: null,
		plan: null,
	});
});

afterEach(() => {
	cleanup();
	vi.clearAllMocks();
	useStore.setState({
		accounts: [],
		activeAccounts: {},
		agents: [],
		uiPrefs: {
			...useStore.getState().uiPrefs,
			hiddenUsageProviders: [],
		},
	});
});

describe("UsageBadge", () => {
	it.each([
		["codex", "windows", CODEX_METER, true],
		["claude", "windows", CLAUDE_METER, false],
		["claude", "macos", CLAUDE_METER, true],
	] as const)(
		"keeps Manage accounts and offers to add a %s account on %s where it can have one",
		async (_provider, platform, meter, offered) => {
			setDesktopPlatform(platform);
			mockUsage({});
			render(<UsageBadge />);
			fireEvent.click(await screen.findByRole("button", { name: meter }));
			expect(screen.getByRole("button", { name: t("usage.action.manageAccounts") })).toBeTruthy();
			const add = screen.queryByRole("button", { name: t("settings.accounts.add") });
			expect(!!add).toBe(offered);
		},
	);

	it.each([
		["claude", CLAUDE_METER],
		["codex", CODEX_METER],
	] as const)(
		"adds a %s account from its usage popover",
		async (providerId, meter) => {
			mockUsage({});
			seedAccounts([{ id: "existing", provider: providerId, name: "work" }], {
				[providerId]: "existing",
			});
			render(<UsageBadge />);
			const trigger = await screen.findByRole("button", { name: meter });
			fireEvent.click(trigger);
			fireEvent.click(
				screen.getByRole("button", { name: t("settings.accounts.add") }),
			);
			const dialog = await screen.findByRole("dialog");
			const input = within(dialog).getByRole("textbox");
			await waitFor(() => expect(document.activeElement).toBe(input));
			expect(
				document.querySelector('[data-slot="provider-usage-popover-content"]'),
			).toBeNull();
			expect(useStore.getState().activeAccounts[providerId]).toBe("existing");
			expect(createAccountDirMock).not.toHaveBeenCalled();
			fireEvent.change(input, { target: { value: "new-work" } });
			fireEvent.click(
				within(dialog).getByRole("button", { name: t("common.add") }),
			);
			await waitFor(() =>
				expect(openStartSignIn).toHaveBeenCalledExactlyOnceWith({
					kind: "command",
					command: expect.stringContaining("/accounts/new-work"),
				}),
			);
			expect(accountPreflightMock).toHaveBeenCalledWith(providerId);
			expect(createAccountDirMock).toHaveBeenCalledWith(providerId, "new-work");
			expect(useStore.getState().accounts).toEqual(
				expect.arrayContaining([
					expect.objectContaining({
						provider: providerId,
						name: "new-work",
						dir: "/accounts/new-work",
					}),
				]),
			);
			// Its sign-in runs over the accounts, which stay to show the login.
			const signIn = await screen.findByRole("dialog", {
				name: t("common.loginWithName", { provider: PROVIDERS[providerId].label, name: "new-work" }),
			});
			const close = { name: t("common.close") };
			fireEvent.click(within(signIn).getByRole("button", close));
			await waitFor(() => expect(signIn.isConnected).toBe(false));
			fireEvent.click(
				within(await screen.findByRole("dialog")).getByRole("button", close),
			);
			await waitFor(() => expect(document.activeElement).toBe(trigger));
		},
	);

	it.each([CLAUDE_METER, CODEX_METER])(
		"opens Settings → Accounts from the %s usage popover",
		async (meter) => {
			mockUsage({});
			const pages: (string | undefined)[] = [];
			const targets: (string | undefined)[] = [];
			const stop = onOpenSettings((page, target) => {
				pages.push(page);
				targets.push(target?.provider);
			});
			try {
				render(<UsageBadge />);
				fireEvent.click(await screen.findByRole("button", { name: meter }));
				fireEvent.click(
					screen.getByRole("button", {
						name: t("usage.action.manageAccounts"),
					}),
				);
				expect(pages).toEqual(["accounts"]);
				expect(targets).toEqual([meter === CLAUDE_METER ? "claude" : "codex"]);
				await waitFor(() =>
					expect(
						document.querySelector(
							'[data-slot="provider-usage-popover-content"]',
						),
					).toBeNull(),
				);
			} finally {
				stop();
			}
		},
	);

	it.each([CLAUDE_METER, CODEX_METER])(
		"returns focus to %s when account creation is dismissed",
		async (meter) => {
			mockUsage({});
			render(<UsageBadge />);
			const trigger = await screen.findByRole("button", { name: meter });
			fireEvent.click(trigger);
			fireEvent.click(
				screen.getByRole("button", { name: t("settings.accounts.add") }),
			);
			const dialog = await screen.findByRole("dialog");
			fireEvent.click(
				within(dialog).getByRole("button", { name: t("common.close") }),
			);
			await waitFor(() => expect(document.activeElement).toBe(trigger));
			expect(createAccountDirMock).not.toHaveBeenCalled();
			expect(useStore.getState().accounts).toEqual([]);
		},
	);

	it("keeps the accounts dialog open when the provider's last account is removed in it", async () => {
		mockUsage({});
		seedAccounts([{ id: "acc-ag", provider: "antigravity", name: "agy-work" }]);
		render(<UsageBadge />);
		fireEvent.click(await screen.findByLabelText(ANTIGRAVITY_METER));
		// Settings → Stats & Usage has nothing about Antigravity to open.
		expect(
			screen.queryByRole("button", { name: t("usage.action.statsUsage") }),
		).toBeNull();
		fireEvent.click(
			screen.getByRole("button", { name: t("settings.accounts.add") }),
		);
		const dialog = await screen.findByRole("dialog");
		act(() => useStore.setState({ accounts: [] }));
		expect(
			document.querySelector(`[aria-label="${ANTIGRAVITY_METER}"]`),
		).toBeNull();
		expect(screen.getByRole("dialog")).toBe(dialog);
	});

	it("says what a refresh did when this computer's backend checks the accounts", async () => {
		mockUsage({ usedPercent: 10 }, { usedPercent: 20 });
		render(<UsageBadge />);
		fireEvent.click(await screen.findByLabelText(CLAUDE_METER));
		const refresh = (await screen.findByRole("button", {
			name: "새로고침",
		})) as HTMLButtonElement;
		const now = Math.floor(Date.now() / 1000);
		// The backend's readings, from its last check a minute ago, or from
		// before it checked them.
		const readings = (checked: boolean) => {
			const checkedAt = now - 60;
			const reports = {
				claude: provider(),
				codex: provider(),
				claudeLogins: checked
					? [
							servedLogin(null, {
								capturedAt: checkedAt,
								source: "check",
								fiveHour: { usedPercent: 10, resetsAt: null },
								lastCheck: { checkedAt, error: null },
							}),
						]
					: [],
			};
			return { fiveHours: reports, twentyFourHours: reports };
		};
		const notChecked = t("usage.source.backendNotCheckedYet");
		const showsLast = t("usage.source.backendShowsLastCheck");
		const answered = async (outcome: unknown, checked = true) => {
			usageRefreshMock.mockResolvedValueOnce({
				...readings(checked),
				refresh: outcome,
			});
			fireEvent.click(refresh);
			expect(refresh.disabled).toBe(true);
			await waitFor(() => expect(refresh.disabled).toBe(false));
		};

		// It could not be asked to check now, and hasn't checked them yet.
		await answered({ outcome: "showedLast" }, false);
		expect(screen.getByRole("status").textContent).toBe(notChecked);
		expect(screen.queryByRole("alert")).toBeNull();
		// As it goes on checking them, the readings are its last check's.
		usageRefreshMock.mockResolvedValueOnce(readings(true));
		await act(() => refreshProviderUsage("claude", []));
		expect(screen.getByRole("status").textContent).toBe(showsLast);

		// It checked and could not reach the provider, or had not finished.
		await answered({ outcome: "unreachable" });
		expect(screen.getByRole("alert").textContent).toBe(
			t("usage.source.refreshFailedKeepLast"),
		);
		expect(screen.queryByRole("status")).toBeNull();

		// It checked: the readings say how.
		await answered({ outcome: "checked" });
		expect(screen.queryByRole("alert")).toBeNull();
		expect(screen.queryByRole("status")).toBeNull();
		expect(usageRefreshMock).toHaveBeenCalledTimes(4);
	});

	it.each([
		["codex", CODEX_METER],
		["claude", CLAUDE_METER],
	] as const)(
		"refreshes %s without switching accounts and retains data on failure",
		async (providerId, meter) => {
			mockUsage({ usedPercent: 10 }, { usedPercent: 20 });
			render(<UsageBadge />);
			fireEvent.click(await screen.findByLabelText(meter));
			const refresh = await screen.findByRole("button", { name: "새로고침" });
			let fail!: (error: Error) => void;
			usageRefreshMock.mockImplementationOnce(
				() =>
					new Promise((_, reject) => {
						fail = reject;
					}),
			);
			fireEvent.click(refresh);
			await waitFor(() =>
				expect(usageRefreshMock).toHaveBeenCalledWith(providerId),
			);
			expect(refresh.getAttribute("aria-busy")).toBe("true");
			expect((refresh as HTMLButtonElement).disabled).toBe(true);
			fireEvent.click(refresh);
			expect(usageRefreshMock).toHaveBeenCalledTimes(1);
			fail(new Error("offline"));
			await screen.findByRole("alert");
			expect(meterRing(meter).dataset.pct).toBe(
				providerId === "claude" ? "10" : "20",
			);
			expect((refresh as HTMLButtonElement).disabled).toBe(false);
			const updated = {
				claude: provider(),
				codex: provider({ usedPercent: 44 }),
				claudeLogins: defaultClaudeLogin({ usedPercent: 33 }),
			};
			usageRefreshMock.mockResolvedValueOnce({
				fiveHours: updated,
				twentyFourHours: updated,
			});
			fireEvent.click(refresh);
			await waitFor(() =>
				expect(meterRing(meter).dataset.pct).toBe(
					providerId === "claude" ? "33" : "44",
				),
			);
			expect(screen.queryByRole("alert")).toBeNull();
			expect(screen.getByRole("button", { name: "새로고침" })).toBe(refresh);
			expect(useStore.getState().activeAccounts).toEqual({});
		},
	);

	it.each([
		["codex", CODEX_METER],
		["claude", CLAUDE_METER],
	] as const)(
		"opening the %s popover checks again when its readings are behind",
		async (providerId, meter) => {
			mockUsage({ usedPercent: 10 }, { usedPercent: 20 });
			checkBehindMock.mockResolvedValue(true);
			let finish!: (value: unknown) => void;
			usageRefreshMock.mockImplementationOnce(
				() =>
					new Promise((resolve) => {
						finish = resolve;
					}),
			);
			render(<UsageBadge />);
			fireEvent.click(await screen.findByLabelText(meter));
			await waitFor(() =>
				expect(usageRefreshMock).toHaveBeenCalledWith(providerId),
			);
			expect(checkBehindMock).toHaveBeenCalledWith(providerId);
			const refresh = screen.getByRole("button", { name: "새로고침" });
			expect(refresh.getAttribute("aria-busy")).toBe("true");
			const updated = {
				claude: provider(),
				codex: provider({ usedPercent: 44 }),
				claudeLogins: defaultClaudeLogin({ usedPercent: 33 }),
			};
			finish({ fiveHours: updated, twentyFourHours: updated });
			await waitFor(() =>
				expect(meterRing(meter).dataset.pct).toBe(
					providerId === "claude" ? "33" : "44",
				),
			);
			expect(refresh.getAttribute("aria-busy")).toBe("false");
			expect(usageRefreshMock).toHaveBeenCalledTimes(1);
		},
	);

	it("opening a popover whose readings are on schedule refreshes nothing", async () => {
		mockUsage({ usedPercent: 10 });
		render(<UsageBadge />);
		fireEvent.click(await screen.findByLabelText(CLAUDE_METER));
		await waitFor(() => expect(checkBehindMock).toHaveBeenCalledWith("claude"));
		const refresh = await screen.findByRole("button", { name: "새로고침" });
		await Promise.resolve();
		expect(refresh.getAttribute("aria-busy")).toBe("false");
		expect(usageRefreshMock).not.toHaveBeenCalled();
	});

	it("실측 %가 없으면 compact ring을 unknown으로 두고 상단 토큰 폴백을 숨긴다", async () => {
		mockUsage({});
		render(<UsageBadge />);
		await screen.findByLabelText(CLAUDE_METER);
		expect(meterRing(CLAUDE_METER).dataset.level).toBe("unknown");
		expect(screen.queryByText("150")).toBeNull();
		expect(screen.queryByText(/\d\s*%/)).toBeNull();
	});

	it("60% 미만 실측치는 ring에 반영하되 상단 숫자는 숨긴다", async () => {
		const now = Math.floor(Date.now() / 1000);
		mockUsage({
			usedPercent: 23.4,
			resetsAt: now + 3600,
			capturedAt: now - 120,
		});
		render(<UsageBadge />);
		await screen.findByLabelText(CLAUDE_METER);
		expect(meterRing(CLAUDE_METER).dataset.pct).toBe("23.4");
		expect(meterRing(CLAUDE_METER).dataset.level).toBe("normal");
		expect(
			screen
				.getByLabelText(CLAUDE_METER)
				.querySelector('[data-slot="usage-meter-label"]'),
		).toBeNull();
	});

	it("60%부터 숫자를 표시하고 85%부터 위험 상태로 올린다", async () => {
		const now = Math.floor(Date.now() / 1000);
		mockUsage(
			{ usedPercent: 60, resetsAt: now + 7200 },
			{ usedPercent: 85, resetsAt: now + 7200 },
		);
		const { container } = render(<UsageBadge />);
		expect(await screen.findByText("60%")).toBeTruthy();
		expect(screen.getByText("85%")).toBeTruthy();
		expect(meterRing(CLAUDE_METER).dataset.level).toBe("warning");
		expect(meterRing(CODEX_METER).dataset.level).toBe("danger");
		// The time until the reset, as the reader's language says it.
		const reset = usageDurationLabel("2h") ?? "";
		expect(reset).not.toBe("");
		expect(
			screen
				.queryAllByText(new RegExp(reset))
				.every((element) => element.classList.contains("sr-only")),
		).toBe(true);
		expect(
			container.querySelector('[data-slot="usage-meter-track"]'),
		).toBeNull();
		expect(container.querySelector(".lucide-chevron-up")).toBeNull();
		expect(
			screen.getByLabelText(CLAUDE_METER).querySelector(".sr-only")
				?.textContent,
		).toContain(reset);
	});

	it("compact ring의 빈 트랙은 패널 배경과 구분되는 테마 전경 중간톤을 쓴다", async () => {
		mockUsage({ usedPercent: 23 }, { usedPercent: 41 });
		const { container } = render(<UsageBadge />);
		await screen.findByLabelText(CLAUDE_METER);

		const tracks = container.querySelectorAll(
			'[data-slot="usage-meter-ring-track"]',
		);
		expect(tracks).toHaveLength(2);
		for (const track of tracks) {
			expect(track.getAttribute("class")).toContain(
				"stroke-muted-foreground/30",
			);
		}
	});

	it("수집기 미설치면 팝오버에 설치 버튼이 뜨고, 클릭하면 설치를 호출한다", async () => {
		mockUsage({});
		collectorInstallMock.mockResolvedValue("installed");
		render(<UsageBadge />);
		fireEvent.click(await screen.findByLabelText(CLAUDE_METER));
		const popover = within(await screen.findByRole("dialog"));
		const install = await popover.findByText("실측 % 수집기 설치");
		fireEvent.click(install);
		await waitFor(() => expect(collectorInstallMock).toHaveBeenCalledTimes(1));
		expect(await popover.findByText(/수집기 설치됨/)).toBeTruthy();
	});

	it("직접 설정한 statusLine(foreign)이면 설치 버튼 대신 안내만 보여준다", async () => {
		mockUsage({});
		collectorStatusMock.mockResolvedValue("foreign");
		render(<UsageBadge />);
		fireEvent.click(await screen.findByLabelText(CLAUDE_METER));
		const popover = within(await screen.findByRole("dialog"));
		expect(await popover.findByText(/직접 설정한 statusLine/)).toBeTruthy();
		expect(popover.queryByText("실측 % 수집기 설치")).toBeNull();
	});

	it("usage_recent 실패 시 배지를 그리지 않는다 (에러 침묵)", async () => {
		usageRecentMock.mockRejectedValue(new Error("backend missing"));
		const { container } = render(<UsageBadge />);
		// 마이크로태스크 소진 후에도 아무것도 렌더되지 않아야 한다
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(container.innerHTML).toBe("");
	});

	it("CL/CX 텍스트 코드 대신 provider 로고를 쓴다", async () => {
		mockUsage({});
		render(<UsageBadge />);
		await screen.findByLabelText(CLAUDE_METER);
		expect(screen.queryByText("CL")).toBeNull();
		expect(screen.queryByText("CX")).toBeNull();
	});

	it("provider ring을 좁은 간격으로 묶고 상시 세로 구분선을 제거한다", async () => {
		mockUsage({});
		const { container } = render(<UsageBadge />);
		await screen.findByLabelText(CLAUDE_METER);

		const meters = container.querySelectorAll(
			'[data-slot="usage-provider-meter"]',
		);
		expect(meters).toHaveLength(2);
		for (const meter of meters) {
			expect(meter.className).not.toMatch(/\bbg-/);
			expect(meter.className).not.toMatch(/\bborder\b/);
		}

		expect(
			container.querySelector('[data-slot="usage-provider-divider"]'),
		).toBeNull();
	});

	it("provider 하나만 표시할 때는 세로 구분선을 남기지 않는다", async () => {
		mockUsage({});
		useStore.setState({
			uiPrefs: {
				...useStore.getState().uiPrefs,
				hiddenUsageProviders: ["codex"],
			},
		});
		const { container } = render(<UsageBadge />);
		await screen.findByLabelText(CLAUDE_METER);

		expect(screen.queryByLabelText(CODEX_METER)).toBeNull();
		expect(
			container.querySelector('[data-slot="usage-provider-divider"]'),
		).toBeNull();
	});

	it("draws a ring for each provider with a login whose use is read", async () => {
		const now = Math.floor(Date.now() / 1000);
		const quota = (group: string, window: string, usedPercent: number) => ({
			group,
			window,
			usedPercent,
			resetsAt: now + 7_200,
		});
		mockUsage({ usedPercent: 10 }, { usedPercent: 20 }, {
			antigravityLogins: [
				servedLogin("acc-ag", {
					capturedAt: now - 60,
					groupWindows: [
						quota("Gemini Models", "5h", 35),
						quota("Claude and GPT models", "weekly", 64),
					],
				}),
			],
		});
		const rings = () =>
			screen
				.getAllByRole("button")
				.map((button) => button.getAttribute("aria-label"));
		seedAccounts([
			{ id: "acc-cl", provider: "claude", name: "claude-work" },
			{ id: "acc-cx", provider: "codex", name: "codex-work" },
		]);
		const { unmount } = render(<UsageBadge />);
		await screen.findByLabelText(CLAUDE_METER);
		expect(rings()).toEqual([CLAUDE_METER, CODEX_METER]);
		unmount();

		seedAccounts(
			[
				{ id: "acc-cl", provider: "claude", name: "claude-work" },
				{ id: "acc-cx", provider: "codex", name: "codex-work" },
				{ id: "acc-ag", provider: "antigravity", name: "agy-work" },
			],
			{ antigravity: "acc-ag" },
		);
		render(<UsageBadge />);
		await screen.findByLabelText(ANTIGRAVITY_METER);
		expect(rings()).toEqual([CLAUDE_METER, CODEX_METER, ANTIGRAVITY_METER]);
		// The group with the most room, and each quota once it is opened.
		expect(meterRing(ANTIGRAVITY_METER).dataset.pct).toBe("35");
		fireEvent.click(screen.getByLabelText(ANTIGRAVITY_METER));
		await waitFor(() =>
			expect(
				[
					...document.querySelectorAll(
						'[data-slot="antigravity-usage-popover"] [data-slot="antigravity-model-limit"]',
					),
				].map((row) => row.textContent),
			).toEqual([
				expect.stringMatching(/Gemini Models.*35%$/),
				expect.stringMatching(/Claude and GPT models.*64%$/),
			]),
		);
		expect(checkBehindMock).toHaveBeenCalledWith("antigravity");
	});

	it("renders Antigravity partial pool exhaustion as amber warning instead of solid red 100%, while keeping the exhausted pool red in the popover", async () => {
		const now = Math.floor(Date.now() / 1000);
		const quota = (group: string, window: string, usedPercent: number) => ({
			group,
			window,
			usedPercent,
			resetsAt: now + 7_200,
		});
		const renderAntigravity = (
			groupWindows: ReturnType<typeof quota>[],
		) => {
			mockUsage(
				{ usedPercent: 10 },
				{ usedPercent: 20 },
				{
					antigravityLogins: [
						servedLogin("acc-ag", {
							capturedAt: now - 60,
							groupWindows,
						}),
					],
				},
			);
			seedAccounts(
				[{ id: "acc-ag", provider: "antigravity", name: "agy-work" }],
				{ antigravity: "acc-ag" },
			);
			return render(<UsageBadge />);
		};

		// Partial exhaustion: Claude and GPT models is 100% (5h), Gemini Models still has room (2% 5h / 52% weekly).
		const partial = renderAntigravity([
			quota("Gemini Models", "5h", 2),
			quota("Gemini Models", "weekly", 52),
			quota("Claude and GPT models", "5h", 100),
			quota("Claude and GPT models", "weekly", 50),
		]);
		const partialButton = await screen.findByLabelText(ANTIGRAVITY_METER);
		const partialRing = meterRing(ANTIGRAVITY_METER);
		expect(partialRing.dataset.level).toBe("warning");
		expect(partialRing.dataset.pct).toBe("52");
		expect(
			partialRing
				.querySelector('[data-slot="usage-meter-ring-value"]')
				?.getAttribute("stroke"),
		).toBe("var(--status-warn)");
		const partialLabel = partialButton.querySelector(
			'[data-slot="usage-meter-label"]',
		);
		expect(partialLabel?.textContent).toBe("52%");
		expect(partialLabel?.className).toContain("text-status-warn");
		expect(partialLabel?.className).not.toContain("text-status-error");

		fireEvent.click(partialButton);
		await waitFor(() => {
			const rows = [
				...document.querySelectorAll(
					'[data-slot="antigravity-usage-popover"] [data-slot="antigravity-model-limit"]',
				),
			];
			expect(rows).toHaveLength(4);
			const exhaustedRow = rows.find((row) =>
				row.textContent?.includes("Claude and GPT models") &&
				row.textContent?.includes("100%"),
			);
			const exhaustedBar = exhaustedRow?.querySelector(
				'[data-slot="usage-popover-limit-value"]',
			);
			expect(exhaustedBar?.getAttribute("data-reached")).toBe("true");
			expect(exhaustedBar?.className).toContain("bg-status-error");
		});
		partial.unmount();

		// Partial exhaustion where the remaining pool is 0%: still clearly visible amber warning.
		const partialZero = renderAntigravity([
			quota("Gemini Models", "5h", 0),
			quota("Gemini Models", "weekly", 0),
			quota("Claude and GPT models", "5h", 100),
			quota("Claude and GPT models", "weekly", 50),
		]);
		const zeroButton = await screen.findByLabelText(ANTIGRAVITY_METER);
		const zeroRing = meterRing(ANTIGRAVITY_METER);
		expect(zeroRing.dataset.level).toBe("warning");
		expect(zeroRing.dataset.pct).toBe("0");
		expect(
			zeroRing
				.querySelector('[data-slot="usage-meter-ring-track"]')
				?.getAttribute("class"),
		).toContain("stroke-status-warn/50");
		expect(
			zeroRing.querySelector('[data-slot="usage-meter-ring-value"]'),
		).toBeNull();
		expect(
			zeroButton.querySelector('[data-slot="usage-meter-label"]')?.textContent,
		).toBe("0%");
		partialZero.unmount();

		// All pools exhausted: solid 100% red danger ring.
		renderAntigravity([
			quota("Gemini Models", "5h", 100),
			quota("Gemini Models", "weekly", 52),
			quota("Claude and GPT models", "5h", 100),
			quota("Claude and GPT models", "weekly", 50),
		]);
		const allFullButton = await screen.findByLabelText(ANTIGRAVITY_METER);
		const allFullRing = meterRing(ANTIGRAVITY_METER);
		expect(allFullRing.dataset.level).toBe("danger");
		expect(allFullRing.dataset.pct).toBe("100");
		expect(
			allFullRing
				.querySelector('[data-slot="usage-meter-ring-value"]')
				?.getAttribute("stroke"),
		).toBe("var(--status-error)");
		const allFullLabel = allFullButton.querySelector(
			'[data-slot="usage-meter-label"]',
		);
		expect(allFullLabel?.textContent).toBe("100%");
		expect(allFullLabel?.className).toContain("text-status-error");
	});

	it("draws Grok Build's plan once it was read, with whose plan it is", async () => {
		const failed = { checkedAt: 100, error: "grok_usage_timeout" };
		mockUsage({}, {}, {
			grokLogins: [servedLogin(null, { capturedAt: null, lastCheck: failed })],
		});
		const { unmount } = render(<UsageBadge />);
		await screen.findByLabelText(CLAUDE_METER);
		expect(screen.queryByLabelText(GROK_METER)).toBeNull();
		unmount();

		const now = Math.floor(Date.now() / 1000);
		mockUsage({}, {}, {
			grokLogins: [
				servedLogin(null, {
					capturedAt: now - 60,
					source: "check",
					weekly: { usedPercent: 27.5, resetsAt: now + 86_400 },
				}),
			],
		});
		accountLoginIdentityMock.mockResolvedValue({
			status: "authenticated",
			email: "person@example.com",
			plan: "Premium",
		});
		const shown = render(<UsageBadge />);
		fireEvent.click(await screen.findByLabelText(GROK_METER));
		expect(await screen.findByText("person@example.com")).toBeTruthy();
		expect(screen.getByText("Premium")).toBeTruthy();
		expect(accountLoginIdentityMock).toHaveBeenCalledWith("grok", undefined);
		// Dure keeps no accounts of it to add to or manage.
		expect(screen.queryByText(t("settings.accounts.add"))).toBeNull();
		expect(screen.queryByText(t("usage.action.manageAccounts"))).toBeNull();
		shown.unmount();

		useStore.getState().setUiPrefs({ hiddenUsageProviders: ["grok"] });
		render(<UsageBadge />);
		await screen.findByLabelText(CLAUDE_METER);
		expect(screen.queryByLabelText(GROK_METER)).toBeNull();
	});

	// 사용자 요청(2026-07-29): codex를 누르면 codex dropdown, claude를 누르면 claude dropdown.
	it("미터마다 자기 provider 팝오버만 연다", async () => {
		mockUsage({});
		seedAccounts(
			[
				{ id: "acc-cl", provider: "claude", name: "claude-work" },
				{ id: "acc-cx", provider: "codex", name: "codex-work" },
			],
			{ claude: "acc-cl", codex: "acc-cx" },
		);
		render(<UsageBadge />);

		fireEvent.click(await screen.findByLabelText(CLAUDE_METER));
		expect(await screen.findAllByText("claude-work")).toHaveLength(1);
		expect(screen.queryByText("codex-work")).toBeNull();

		fireEvent.click(screen.getByLabelText(CODEX_METER));
		expect(await screen.findAllByText("codex-work")).toHaveLength(1);
		expect(screen.queryByText("claude-work")).toBeNull();
	});

	it("Claude와 Codex가 테마 표면·헤더·액션 구조를 공유한다", async () => {
		mockUsage({ usedPercent: 21 }, { usedPercent: 34 });
		render(<UsageBadge />);

		fireEvent.click(await screen.findByLabelText(CLAUDE_METER));
		const claudePopover = document.querySelector<HTMLElement>(
			'[data-slot="claude-usage-popover"]',
		);
		expect(claudePopover).not.toBeNull();
		expect(claudePopover?.className).toContain("bg-glass-menu");
		expect(claudePopover?.className).toContain("ring-glass-menu-hairline");
		expect(
			claudePopover?.querySelector(
				'[data-slot="provider-usage-popover-content"]',
			),
		).not.toBeNull();
		expect(
			claudePopover?.querySelector(
				'[data-slot="provider-usage-popover-header"]',
			),
		).not.toBeNull();
		expect(
			within(claudePopover as HTMLElement).getByRole("button", {
				name: "통계 · 사용량",
			}),
		).toBeTruthy();

		fireEvent.click(screen.getByRole("button", { name: CLAUDE_METER }));
		fireEvent.click(screen.getByRole("button", { name: CODEX_METER }));
		const codexPopover = await waitFor(() => {
			const element = document.querySelector<HTMLElement>(
				'[data-slot="codex-usage-popover"]',
			);
			expect(element).not.toBeNull();
			return element as HTMLElement;
		});
		// 메뉴와 같은 유리 재질을 쓴다 — 두 provider가 같은 표면을 공유한다는
		// 계약은 그대로고, 그 표면이 불투명 pane에서 메뉴 유리로 바뀌었다.
		expect(codexPopover.className).toContain("bg-glass-menu");
		expect(codexPopover.className).toContain("ring-glass-menu-hairline");
		expect(codexPopover.className).not.toContain("bg-glass-pane");
		expect(
			codexPopover.querySelector(
				'[data-slot="provider-usage-popover-content"]',
			),
		).not.toBeNull();
		expect(
			codexPopover.querySelector('[data-slot="provider-usage-popover-header"]'),
		).not.toBeNull();
		expect(
			within(codexPopover).getByRole("button", { name: "통계 · 사용량" }),
		).toBeTruthy();
	});

	it("수집 전 Claude 팝오버를 계정 헤더·간결한 사용량·설치 액션으로 그린다", async () => {
		mockUsage({});
		render(<UsageBadge />);
		fireEvent.click(await screen.findByLabelText(CLAUDE_METER));

		const popover = document.querySelector<HTMLElement>(
			'[data-slot="claude-usage-popover"]',
		);
		expect(popover).not.toBeNull();
		const view = within(popover as HTMLElement);
		expect(view.getByText("Claude")).toBeTruthy();
		expect(view.getByText("5시간 토큰")).toBeTruthy();
		expect(
			view.getByText(
				"한도 %는 로컬 로그에 없습니다. 수집기를 설치하면 실측 %가 표시됩니다.",
			),
		).toBeTruthy();
		expect(view.getByRole("button", { name: "통계 · 사용량" })).toBeTruthy();
		expect(
			view.getByRole("button", { name: "실측 % 수집기 설치" }),
		).toBeTruthy();
	});

	it("수집 후 Claude 팝오버를 주간 전체 모델 한도·세부 토큰·측정 시각 상태로 그린다", async () => {
		const now = Math.floor(Date.now() / 1000);
		mockUsage({
			usedPercentWeekly: 42,
			weeklyResetsAt: now + 5 * 86400,
			capturedAt: now - 300,
		});
		render(<UsageBadge />);
		fireEvent.click(await screen.findByLabelText(CLAUDE_METER));

		const popover = document.querySelector<HTMLElement>(
			'[data-slot="claude-usage-popover"]',
		);
		expect(popover).not.toBeNull();
		const view = within(popover as HTMLElement);
		expect(view.getByText("주간 · 전체 모델")).toBeTruthy();
		// statusLine은 모델별 주간 창을 주지 않는다 — 값 없는 자리표시 행을 그리지 않는다.
		const limitRows = (popover as HTMLElement).querySelectorAll(
			'[data-slot="usage-popover-limit"]',
		);
		expect(limitRows).toHaveLength(1);
		expect(limitRows[0]?.textContent).not.toContain("—");
		expect(view.getByText(/에 초기화/)).toBeTruthy();
		expect(view.getByText("42%", { exact: false })).toBeTruthy();
		expect(view.getByText("입력 · 출력 · 캐시 쓰기")).toBeTruthy();
		expect(view.getByText("24h 총 토큰")).toBeTruthy();
		expect(view.getByText("작업 중 에이전트")).toBeTruthy();
		expect(
			view.getByText(
				t("usage.source.statusLineCapturedDetail", { ago: "5분" }),
			),
		).toBeTruthy();
	});

	it("일반 Codex와 별도 모델 한도를 섞지 않고 함께 표시한다", async () => {
		const now = Math.floor(Date.now() / 1000);
		mockUsage(
			{},
			{
				usedPercent: 12,
				usedPercentWeekly: 34,
				resetsAt: now + 3600,
				weeklyResetsAt: now + 86400,
				rateLimits: [
					{
						limitId: "codex",
						limitName: null,
						usedPercent: 12,
						usedPercentWeekly: 34,
						resetsAt: now + 3600,
						weeklyResetsAt: now + 86400,
					},
					{
						limitId: "codex_bengalfox",
						limitName: "GPT-5.3-Codex-Spark",
						usedPercent: 77,
						usedPercentWeekly: 81,
						resetsAt: now + 7200,
						weeklyResetsAt: now + 2 * 86400,
					},
				],
			},
		);
		render(<UsageBadge />);

		await screen.findByLabelText(CODEX_METER);
		expect(meterRing(CODEX_METER).dataset.pct).toBe("77");
		fireEvent.click(screen.getByLabelText(CODEX_METER));

		expect(await screen.findByText("주간 · 전체 모델")).toBeTruthy();
		expect(screen.getByText("주간 · GPT-5.3-Codex-Spark")).toBeTruthy();
		// The general budget shows its 5-hour row beside the weekly one.
		expect(screen.getByText("12%")).toBeTruthy();
		expect(screen.getByText("34%")).toBeTruthy();
		const modelLimits = document.querySelectorAll(
			'[data-slot="codex-model-limit"]',
		);
		// The model's five hours, which the ring counts, then its week.
		expect(modelLimits).toHaveLength(2);
		expect(modelLimits[0]?.textContent).toContain("77%");
		expect(modelLimits[1]?.textContent).toContain("81%");
	});

	it("계정 행을 클릭하면 그 provider의 활성 계정이 바뀌고, 활성 행은 클릭할 수 없다", async () => {
		mockUsage({});
		seedAccounts(
			[
				{ id: "acc-a", provider: "codex", name: "codex-a" },
				{ id: "acc-b", provider: "codex", name: "codex-b" },
			],
			{ codex: "acc-a" },
		);
		render(<UsageBadge />);
		fireEvent.click(await screen.findByLabelText(CODEX_METER));
		await openAccountMenu("Codex");

		const activeRow = await screen.findByRole("menuitemradio", {
			name: /codex-a/,
		});
		expect(activeRow.getAttribute("aria-checked")).toBe("true");

		const otherRow = screen.getByRole("menuitemradio", { name: /codex-b/ });
		fireEvent.click(otherRow);
		expect(useStore.getState().activeAccounts.codex).toBe("acc-b");
	});

	it("로그아웃이 확인된 계정은 기존 provider 로그인 pane을 열 수 있다", async () => {
		mockUsage({});
		accountLoginIdentityMock.mockImplementation(
			(_provider: string, dir?: string) =>
				Promise.resolve({
					status:
						dir === "/accounts/logged-out"
							? "unauthenticated"
							: "authenticated",
					email: null,
					plan: null,
				}),
		);
		seedAccounts(
			[{ id: "acc-logged-out", provider: "codex", name: "logged-out" }],
			{ codex: "acc-logged-out" },
		);
		render(<UsageBadge />);
		fireEvent.click(await screen.findByLabelText(CODEX_METER));
		await openAccountMenu("Codex");

		const login = await screen.findByRole("menuitem", {
			name: "Codex 로그인 · logged-out",
		});
		login.focus();
		fireEvent.click(login);
		expect(openStartSignIn).toHaveBeenCalledExactlyOnceWith({
			kind: "command",
			command: providerLoginCmd("codex", {
				id: "acc-logged-out", provider: "codex", name: "logged-out", dir: "/accounts/logged-out",
			}),
		});
		// The menu closes; the dialog it opened stays.
		await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
		const signIn = screen.getByRole("dialog", { name: "Codex 로그인 · logged-out" });
		// The item went with its menu, so the keyboard goes back to the menu's button.
		fireEvent.click(within(signIn).getByRole("button", { name: t("common.close") }));
		await waitFor(() =>
			expect(document.activeElement?.getAttribute("aria-haspopup")).toBe("menu"),
		);
	});

	it("opens usage-detail account login over the detail", async () => {
		accountLoginIdentityMock.mockResolvedValue({
			status: "unauthenticated",
			email: null,
			plan: null,
		});
		seedAccounts([
			{ id: "detail-login", provider: "claude", name: "detail-login" },
		]);
		render(
			<ProviderUsageDetail
				provider="claude"
				reports={{
					u5: {
						claude: provider(),
						codex: provider(),
						codexAccounts: [],
						codexLogins: [],
					},
					u24: null,
					nowSec: Date.now() / 1000,
					collector: null,
				}}
				install={{ installing: false, onInstall: vi.fn() }}
			/>,
		);
		fireEvent.click(
			await screen.findByRole("button", { name: "Claude Code 로그인 · detail-login" }),
		);
		expect(openStartSignIn).toHaveBeenCalledExactlyOnceWith({
			kind: "command",
			command: "env CLAUDE_CONFIG_DIR='/accounts/detail-login' claude auth login",
		});
		expect(screen.getByRole("dialog", { name: "Claude Code 로그인 · detail-login" })).toBeTruthy();
	});

	it("lists the active Claude account's model weekly window in the usage detail", async () => {
		const now = Math.floor(Date.now() / 1000);
		seedAccounts([{ id: "detail-check", provider: "claude", name: "detail-check" }], {
			claude: "detail-check",
		});
		render(
			<ProviderUsageDetail
				provider="claude"
				reports={{
					u5: {
						claude: provider(),
						codex: provider(),
						codexAccounts: [],
						codexLogins: [],
						claudeLogins: [
							servedLogin("detail-check", {
								capturedAt: now - 120,
								source: "check",
								weekly: { usedPercent: 44, resetsAt: now + 2 * 86400 },
								modelWeekly: [
									{ model: "Fable 5.1", usedPercent: 97, resetsAt: now + 2 * 86400 },
								],
								lastCheck: { checkedAt: now - 60, error: "claude_usage_rate_limited" },
							}),
						],
					},
					u24: null,
					nowSec: now,
					collector: "installed",
				}}
				install={{ installing: false, onInstall: vi.fn() }}
			/>,
		);
		const row = document.querySelector('[data-slot="claude-model-limit"]');
		expect(row?.textContent).toContain("주간 · Fable 5.1");
		expect(row?.textContent).toContain("97%");
		// A failed check keeps its last reading and says so.
		expect(
			screen.getByText(
				t("usage.source.accountCheckFailedKeepLast", { ago: "2분" }),
			),
		).toBeTruthy();
	});

	it("draws a window that reset since an expired login's reading without a bar or share", () => {
		const now = Math.floor(Date.now() / 1000);
		const capturedAt = now - 4 * 86400;
		render(
			<ProviderUsageDetail
				provider="claude"
				reports={{
					u5: {
						claude: provider(),
						codex: provider(),
						codexAccounts: [],
						codexLogins: [],
						claudeLogins: [
							servedLogin(null, {
								capturedAt,
								source: "check",
								resetWindows: [{ kind: "weekly", resetAt: now - 3600 }],
								lastCheck: { checkedAt: now - 60, error: "claude_usage_login_expired" },
							}),
						],
					},
					u24: null,
					nowSec: now,
					collector: "installed",
				}}
				install={{ installing: false, onInstall: vi.fn() }}
			/>,
		);
		const at = (sec: number) => momentLabel(sec * 1000, Date.now());
		const row = document.querySelector('[data-slot="usage-popover-limit"]');
		expect(row?.textContent).toBe(
			`${t("usage.window.weeklyAllModels")}${t("usage.reset.passedStandalone", { time: at(now - 3600) })}`,
		);
		expect(row?.querySelector('[data-slot="usage-popover-limit-value"]')).toBeNull();
		expect(
			screen.getByText(t("usage.account.notCheckedSince", { time: at(capturedAt) })),
		).toBeTruthy();
	});

	it("Claude 팝오버 헤더의 계정 메뉴에서 활성 계정을 바꾼다", async () => {
		const now = Math.floor(Date.now() / 1000);
		accountLoginIdentityMock.mockImplementation(
			(_provider: string, dir?: string) =>
				Promise.resolve({
					status: "authenticated",
					email: dir?.endsWith("claude-a")
						? "a@example.com"
						: dir?.endsWith("claude-b")
							? "b@example.com"
							: null,
					plan: null,
				}),
		);
		mockUsage(
			{},
			{},
			{
				claudeLogins: [
					servedLogin("acc-a", {
						capturedAt: now - 60,
						fiveHour: { usedPercent: 22, resetsAt: now + 5400 },
						weekly: { usedPercent: 35, resetsAt: now + 86400 },
					}),
					servedLogin("acc-b", {
						capturedAt: now - 7200,
						fiveHour: { usedPercent: 81, resetsAt: now + 1800 },
						weekly: { usedPercent: 90, resetsAt: now + 43200 },
					}),
				],
			},
		);
		seedAccounts(
			[
				{ id: "acc-a", provider: "claude", name: "claude-a" },
				{ id: "acc-b", provider: "claude", name: "claude-b" },
			],
			{ claude: "acc-a" },
		);
		render(<UsageBadge />);
		fireEvent.click(await screen.findByLabelText(CLAUDE_METER));
		fireEvent.pointerDown(
			await screen.findByRole("button", { name: "Claude 계정 전환" }),
			{ button: 0, ctrlKey: false },
		);

		const activeRow = await screen.findByRole("menuitemradio", {
			name: "Claude Code a@example.com",
		});
		expect(activeRow.getAttribute("aria-checked")).toBe("true");
		expect(activeRow.textContent).toContain("22%");
		expect(activeRow.textContent).toContain("1시간 30분 후 초기화");

		const otherRow = screen.getByRole("menuitemradio", {
			name: "Claude Code b@example.com",
		});
		// Weekly 90% is in the danger band and tighter than 5h 81%.
		expect(otherRow.textContent).toContain("90%");
		expect(otherRow.textContent).toContain("12시간 후 초기화");
		expect(
			screen.getByRole("menuitemradio", { name: "Claude Code 시스템 로그인" })
				.textContent,
		).not.toContain("%");
		fireEvent.click(otherRow);
		expect(useStore.getState().activeAccounts.claude).toBe("acc-b");
	});

	it("shows each Claude account's own model weekly window from the account usage check", async () => {
		const now = Math.floor(Date.now() / 1000);
		const checkLogin = (weekly: number, fable: number) => ({
			capturedAt: now - 60,
			source: "check" as const,
			lastCheck: { checkedAt: now - 60, error: null },
			fiveHour: { usedPercent: 12, resetsAt: now + 3600 },
			weekly: { usedPercent: weekly, resetsAt: now + 3 * 86400 },
			modelWeekly: [
				{ model: "Fable 5.1", usedPercent: fable, resetsAt: now + 86400 + 7200 },
			],
		});
		mockUsage(
			{},
			{},
			{
				// Each account's check is newer than any statusLine reading, so
				// the report serves its windows.
				// Names differ from other tests: login identities are cached by dir.
				claudeLogins: [
					servedLogin("acc-a", checkLogin(30, 100)),
					servedLogin("acc-b", checkLogin(20, 10)),
				],
			},
		);
		seedAccounts(
			[
				{ id: "acc-a", provider: "claude", name: "check-a" },
				{ id: "acc-b", provider: "claude", name: "check-b" },
			],
			{ claude: "acc-a" },
		);
		render(<UsageBadge />);
		await screen.findByLabelText(CLAUDE_METER);
		// The ring does not hide the full model window behind the 5h 12%.
		expect(meterRing(CLAUDE_METER).dataset.pct).toBe("100");
		fireEvent.click(screen.getByLabelText(CLAUDE_METER));

		const popover = document.querySelector<HTMLElement>(
			'[data-slot="claude-usage-popover"]',
		) as HTMLElement;
		const view = within(popover);
		expect(view.getByText("5시간 한도")).toBeTruthy();
		expect(view.getByText("12%")).toBeTruthy();
		const modelLimits = popover.querySelectorAll(
			'[data-slot="claude-model-limit"]',
		);
		expect(modelLimits).toHaveLength(1);
		expect(modelLimits[0]?.textContent).toContain("주간 · Fable 5.1");
		expect(modelLimits[0]?.textContent).toContain("100%");
		expect(modelLimits[0]?.textContent).toContain("1일 2시간 후 초기화");
		expect(
			view.getByText(t("usage.source.checkedAgo", { ago: "1분" })),
		).toBeTruthy();

		fireEvent.pointerDown(
			screen.getByRole("button", { name: "Claude 계정 전환" }),
			{ button: 0, ctrlKey: false },
		);
		const other = await screen.findByRole("menuitemradio", {
			name: "Claude Code check-b",
		});
		const menuContent = other.closest('[data-slot="dropdown-menu-content"]');
		expect(menuContent?.className).toContain("bg-glass-pane");
		expect(menuContent?.className).toContain("backdrop-blur-none");
		expect(menuContent?.className).not.toContain("backdrop-blur-[15px]");
		const otherModel = other.querySelector(
			'[data-slot="account-menu-separate-limit"]',
		);
		expect(otherModel?.textContent).toContain("주간 · Fable 5.1");
		expect(otherModel?.textContent).toContain("10%");
		expect(other.getAttribute("aria-description")).toContain("Fable 5.1");
	});

	it("never leaves an expired login's account row blank after its windows reset", async () => {
		const now = Math.floor(Date.now() / 1000);
		const capturedAt = now - 4 * 86400;
		const weeklyResetAt = now - 3600;
		mockUsage({}, {}, {
			// The server's weekly_all row is the weekly window it already
			// reported, so no window of its own reset.
			claudeLogins: [
				servedLogin("acc-idle", {
					capturedAt,
					source: "check",
					resetWindows: [
						{ kind: "fiveHour", resetAt: capturedAt + 3600 },
						{ kind: "weekly", resetAt: weeklyResetAt },
						{ kind: "modelWeekly", name: "Fable 5.1", resetAt: weeklyResetAt },
					],
					lastCheck: { checkedAt: now - 120, error: "claude_usage_login_expired" },
				}),
			],
		});
		// Names differ from other tests: login identities are cached by dir.
		seedAccounts([
			{ id: "acc-busy", provider: "claude", name: "expired-busy" },
			{ id: "acc-idle", provider: "claude", name: "expired-idle" },
		], { claude: "acc-busy" });
		render(<UsageBadge />);
		fireEvent.click(await screen.findByLabelText(CLAUDE_METER));
		await openAccountMenu("Claude");
		const row = await screen.findByRole("menuitemradio", {
			name: "Claude Code expired-idle",
		});
		const at = (sec: number) => momentLabel(sec * 1000, Date.now());
		// The weekly windows, Fable's and the server's weekly_all row of the
		// same window, reset together: one line says when, never a share.
		const general = row.querySelector('[data-slot="account-menu-detail"]');
		expect(general?.textContent).toBe(
			t("usage.reset.weeklyLimitsAt", { time: at(weeklyResetAt) }),
		);
		expect(row.querySelector('[data-slot="account-menu-separate-limit"]')).toBeNull();
		expect(row.textContent).not.toMatch(/\d+%/);
		expect(row.textContent).not.toContain("weekly_all");
		const note = t("usage.account.notCheckedSince", { time: at(capturedAt) });
		expect(
			row.querySelector('[data-slot="account-menu-usage-note"]')?.textContent,
		).toBe(note);
		// What renews it is the note's tooltip and in the description, not a line.
		expect(row.textContent).not.toContain(t("usage.account.notCheckedHint"));
		expect(row.getAttribute("aria-description")).toContain(note);
		expect(row.querySelector('[data-slot="account-menu-usage-note"] .whitespace-nowrap')?.textContent).toBe(at(capturedAt));
		expect(row.getAttribute("aria-description")).toContain(
			t("usage.account.notCheckedHint"),
		);
	});

	it("shows each account's own reset credits separately from workspace credits", async () => {
		const now = Math.floor(Date.now() / 1000);
		const snapshots = [
			{ id: "acc-a", balance: "1250.5", resets: 0 },
			{ id: "acc-b", balance: "0", resets: 3 },
		].map(({ id, balance, resets }) => ({
			credentialId: id,
			capturedAt: now,
			attemptedAt: now,
			error: null,
			rateLimitResetsAvailable: resets,
			rateLimits: [
				{
					limitId: "codex",
					limitName: null,
					usedPercent: 22,
					usedPercentWeekly: null,
					resetsAt: now + 3600,
					weeklyResetsAt: null,
					credits: { hasCredits: balance !== "0", unlimited: false, balance },
				},
			],
		}));
		mockUsage({}, {}, { codexChecks: snapshots });
		seedAccounts(
			[
				{ id: "acc-a", provider: "codex", name: "codex-a" },
				{ id: "acc-b", provider: "codex", name: "codex-b" },
			],
			{ codex: "acc-a" },
		);
		render(<UsageBadge />);
		fireEvent.click(await screen.findByLabelText(CODEX_METER));
		await openAccountMenu("Codex");
		const current = screen.getByRole("menuitemradio", {
			name: "Codex codex-a",
		});
		const other = screen.getByRole("menuitemradio", { name: "Codex codex-b" });
		expect(current.textContent).toContain("1,250.5");
		expect(other.textContent).toContain("크레딧 0");
		expect(current.textContent).toContain("한도 초기화 0회");
		expect(other.textContent).toContain("한도 초기화 3회");
		expect(
			screen.getByRole("menuitemradio", { name: "Codex 시스템 로그인" }).textContent,
		).not.toContain("한도 초기화 3회");
		expect(
			screen.getByRole("menuitemradio", { name: "Codex 시스템 로그인" }).textContent,
		).not.toContain("1,250.5");
		expect(current.getAttribute("aria-checked")).toBe("true");
		fireEvent.click(other);
		expect(useStore.getState().activeAccounts.codex).toBe("acc-b");
	});

	it("사용하지 않은 Codex 계정도 마지막 snapshot을 한 목록에 보존해 표시한다", async () => {
		const now = Math.floor(Date.now() / 1000);
		mockUsage(
			{},
			{ usedPercent: 67 },
			{
				codexChecks: [
					{
						credentialId: "acc-a",
						capturedAt: now - 60,
						attemptedAt: now - 60,
						error: null,
						rateLimits: [
							{
								limitId: "codex",
								limitName: null,
								usedPercent: 22,
								usedPercentWeekly: 35,
								resetsAt: now + 5400,
								weeklyResetsAt: now + 86400,
							},
						],
					},
					{
						credentialId: "acc-b",
						capturedAt: now - 7200,
						attemptedAt: now - 60,
						error: "codex_usage_unavailable",
						rateLimits: [
							{
								limitId: "codex",
								limitName: null,
								usedPercent: 81,
								usedPercentWeekly: 90,
								resetsAt: now + 1800,
								weeklyResetsAt: now + 43200,
							},
						],
					},
				],
			},
		);
		seedAccounts(
			[
				{ id: "acc-a", provider: "codex", name: "codex-a" },
				{ id: "acc-b", provider: "codex", name: "codex-b" },
			],
			{ codex: "acc-a" },
		);
		render(<UsageBadge />);
		fireEvent.click(await screen.findByLabelText(CODEX_METER));
		await openAccountMenu("Codex");

		const rows = document.querySelectorAll(
			'[data-slot="codex-subscription-usage"]',
		);
		expect(rows).toHaveLength(3);
		expect(
			screen.getByRole("menuitemradio", { name: "Codex 시스템 로그인" }).textContent,
		).not.toContain("67%");
		const current = screen.getByRole("menuitemradio", {
			name: "Codex codex-a",
		});
		expect(current.textContent).toContain("22%");
		expect(current.textContent).toContain("1시간 30분 후 초기화");
		const retained = screen.getByRole("menuitemradio", {
			name: "Codex codex-b",
		});
		// Weekly 90% is in the danger band and tighter than 5h 81%.
		expect(retained.textContent).toContain("90%");
		expect(retained.textContent).toContain("12시간 후 초기화");
	});

	it("'기본' 행의 접근성 이름은 provider로 한정된다", async () => {
		mockUsage({});
		seedAccounts([{ id: "acc-cx", provider: "codex", name: "codex-work" }]);
		render(<UsageBadge />);
		fireEvent.click(await screen.findByLabelText(CODEX_METER));
		await openAccountMenu("Codex");
		const row = await screen.findByRole("menuitemradio", { name: /시스템 로그인$/ });
		expect(row.getAttribute("aria-label")).toBe("Codex 시스템 로그인");
	});

	it("기본(계정 미지정) 행을 클릭하면 활성 계정 지정이 해제된다", async () => {
		mockUsage({});
		seedAccounts([{ id: "acc-a", provider: "codex", name: "codex-a" }], {
			codex: "acc-a",
		});
		render(<UsageBadge />);
		fireEvent.click(await screen.findByLabelText(CODEX_METER));
		await openAccountMenu("Codex");
		fireEvent.click(screen.getByRole("menuitemradio", { name: /시스템 로그인/ }));
		expect(useStore.getState().activeAccounts.codex).toBeUndefined();
	});

	// 사용자 보고(2026-07-29): 계정을 바꿔도 사용량이 그대로였다.
	it("활성 Claude 계정을 바꾸면 그 계정의 실측 한도가 표시된다", async () => {
		const now = Math.floor(Date.now() / 1000);
		mockUsage(
			{},
			{},
			{
				claudeLogins: [
					servedLogin(null, {
						capturedAt: now - 60,
						fiveHour: { usedPercent: 7, resetsAt: now + 3600 },
					}),
					servedLogin("acc-cl", {
						capturedAt: now - 60,
						fiveHour: { usedPercent: 61, resetsAt: now + 3600 },
					}),
				],
			},
		);
		seedAccounts([{ id: "acc-cl", provider: "claude", name: "claude-work" }]);
		render(<UsageBadge />);
		await screen.findByLabelText(CLAUDE_METER);
		expect(meterRing(CLAUDE_METER).dataset.pct).toBe("7");
		expect(
			screen
				.getByLabelText(CLAUDE_METER)
				.querySelector('[data-slot="usage-meter-label"]'),
		).toBeNull();

		useStore.setState({ activeAccounts: { claude: "acc-cl" } });
		await waitFor(() => expect(meterRing(CLAUDE_METER).dataset.pct).toBe("61"));
		expect(
			screen
				.getByLabelText(CLAUDE_METER)
				.querySelector('[data-slot="usage-meter-label"]')?.textContent,
		).toBe("61%");
	});

	it("수집 이력이 없는 Claude 계정은 다른 계정 %를 빌려오지 않는다", async () => {
		const now = Math.floor(Date.now() / 1000);
		mockUsage(
			{},
			{},
			{
				claudeLogins: [
					servedLogin(null, {
						capturedAt: now - 60,
						fiveHour: { usedPercent: 7, resetsAt: now + 3600 },
					}),
				],
			},
		);
		seedAccounts([{ id: "acc-cl", provider: "claude", name: "claude-work" }], {
			claude: "acc-cl",
		});
		render(<UsageBadge />);
		// unknown ring만 뜨고 다른 계정의 %나 토큰을 상단에 빌려오지 않는다.
		await screen.findByLabelText(CLAUDE_METER);
		expect(meterRing(CLAUDE_METER).dataset.level).toBe("unknown");
		expect(screen.queryByText("150")).toBeNull();
		expect(screen.queryByText(/\d\s*%/)).toBeNull();
	});

	it("활성 Codex 계정을 바꾸면 저널로 귀속된 그 계정 세션만 센다", async () => {
		const now = Math.floor(Date.now() / 1000);
		mockUsage(
			{},
			{ usedPercent: 78 },
			{
				codexAccounts: [
					{
						credentialId: "acc-a",
						attributed: true,
						observedOnly: false,
						usage: provider({ usedPercent: 12, resetsAt: now + 3600 }),
					},
					{
						credentialId: "acc-b",
						attributed: true,
						observedOnly: false,
						usage: provider({ usedPercent: 90, resetsAt: now + 3600 }),
					},
				],
			},
		);
		seedAccounts(
			[
				{ id: "acc-a", provider: "codex", name: "codex-a" },
				{ id: "acc-b", provider: "codex", name: "codex-b" },
			],
			{ codex: "acc-a" },
		);
		render(<UsageBadge />);
		await screen.findByLabelText(CODEX_METER);
		expect(meterRing(CODEX_METER).dataset.pct).toBe("12");
		expect(
			screen
				.getByLabelText(CODEX_METER)
				.querySelector('[data-slot="usage-meter-label"]'),
		).toBeNull();

		useStore.setState({ activeAccounts: { codex: "acc-b" } });
		await waitFor(() => expect(meterRing(CODEX_METER).dataset.pct).toBe("90"));
		expect(
			screen
				.getByLabelText(CODEX_METER)
				.querySelector('[data-slot="usage-meter-label"]')?.textContent,
		).toBe("90%");
		// 전체 합계(78%)는 계정 값인 척 나타나지 않는다
		expect(screen.queryByText(/78%/)).toBeNull();
	});

	it("귀속 기록이 하나도 없으면 전체 합계를 쓰되 그 사실을 밝힌다", async () => {
		const now = Math.floor(Date.now() / 1000);
		mockUsage(
			{},
			{ usedPercent: 78, resetsAt: now + 3600 },
			{
				codexAccounts: [
					{
						credentialId: null,
						attributed: false,
						observedOnly: false,
						usage: provider({}),
					},
				],
			},
		);
		render(<UsageBadge />);
		fireEvent.click(await screen.findByLabelText(CODEX_METER));
		expect(
			await screen.findByText(/계정 귀속 기록이 없어 지금 값은 합계/),
		).toBeTruthy();
	});

	// codex-crispy 사례: 재부착만 있는 장수 세션. 숫자는 보이되 근거 등급을 밝힌다.
	it("관측 전용 계정은 숫자를 보여주되 근거가 재부착 관측임을 밝힌다", async () => {
		const now = Math.floor(Date.now() / 1000);
		mockUsage(
			{},
			{ usedPercent: 78 },
			{
				codexAccounts: [
					{
						credentialId: "acc-crispy",
						attributed: true,
						observedOnly: true,
						usage: provider({ usedPercent: 21, resetsAt: now + 3600 }),
					},
				],
			},
		);
		seedAccounts(
			[{ id: "acc-crispy", provider: "codex", name: "codex-crispy" }],
			{ codex: "acc-crispy" },
		);
		render(<UsageBadge />);
		await screen.findByLabelText(CODEX_METER);
		expect(meterRing(CODEX_METER).dataset.pct).toBe("21");
		expect(
			screen
				.getByLabelText(CODEX_METER)
				.querySelector('[data-slot="usage-meter-label"]'),
		).toBeNull();
		fireEvent.click(screen.getByLabelText(CODEX_METER));
		const popover = await screen.findByRole("dialog", {
			name: CODEX_METER,
		});
		expect(within(popover).getAllByText(/21%/)).toHaveLength(1);
		expect(await screen.findByText(/재부착 관측 기준/)).toBeTruthy();
		expect(screen.queryByText(/계정 귀속 기록이 없어/)).toBeNull();
	});

	it("explains local selection scope, distinguishes same-email workspaces and unknown identities, retains an active alias, exposes alternate sources, and places signed-out entries at the end", async () => {
		rereadLoginIdentity("claude", undefined);
		const now = Math.floor(Date.now() / 1000);
		const thursdayReset = now + 3 * 86_400;
		const workDir = "/accounts/claude-synth-work";
		const personalDir = "/accounts/claude-synth-personal";
		const unknownDir = "/accounts/claude-synth-unknown";
		const expiredDir = "/accounts/claude-synth-expired";

		knownBackendLoginsMock.mockImplementation(
			(profileId: string, providerId: string) =>
				profileId === "local" && providerId === "claude"
					? {
							readAtMs: now * 1000,
							registry: {
								policy: null,
								profiles: [
									{
										providerId: "claude",
										referenceId: "acc-synth-work",
										credentialGeneration: "gen-synth-work",
									},
									{
										providerId: "claude",
										referenceId: "claude-synth-work",
										credentialGeneration: "gen-synth-work",
									},
									{
										providerId: "claude",
										referenceId: "acc-synth-personal",
										credentialGeneration: "gen-synth-personal",
									},
								],
								defaultProviderIdentity: "user-synth:ws-work",
								logins: new Map([
									[
										"gen-synth-work",
										{
											signedIn: true,
											usage: null,
											providerIdentity: "user-synth:ws-work",
										},
									],
									[
										"gen-synth-personal",
										{
											signedIn: true,
											usage: null,
											providerIdentity: "user-synth:ws-personal",
										},
									],
								]),
							},
						}
					: undefined,
		);

		accountLoginIdentityMock.mockImplementation(
			(_providerId: string, dir?: string) => {
				if (dir === undefined) {
					return Promise.resolve({
						status: "authenticated",
						email: "alex@example.com",
						plan: "Max",
					});
				}
				if (dir === workDir) {
					return Promise.resolve({
						status: "authenticated",
						email: "alex@example.com",
						plan: "Max",
					});
				}
				if (dir === personalDir) {
					return Promise.resolve({
						status: "authenticated",
						email: "alex@example.com",
						plan: "Pro",
					});
				}
				if (dir === unknownDir) {
					return Promise.resolve({
						status: "unknown",
						email: "alex@example.com",
						plan: null,
					});
				}
				if (dir === expiredDir) {
					return Promise.resolve({
						status: "unauthenticated",
						email: "alex@example.com",
						plan: null,
					});
				}
				return Promise.resolve({ status: "unknown", email: null, plan: null });
			},
		);

		mockUsage(
			{},
			{},
			{
				claudeLogins: [
					servedLogin("claude-synth-work", {
						capturedAt: now - 60,
						source: "check",
						fiveHour: { usedPercent: 18, resetsAt: now + 7_200 },
						weekly: { usedPercent: 100, resetsAt: thursdayReset },
					}),
					servedLogin("acc-synth-personal", {
						capturedAt: now - 60,
						source: "check",
						fiveHour: { usedPercent: 12, resetsAt: now + 7_200 },
					}),
				],
			},
		);

		useStore.setState({
			accounts: [
				{
					id: "acc-synth-expired",
					provider: "claude",
					name: "expired",
					dir: expiredDir,
				},
				{
					id: "acc-synth-work",
					provider: "claude",
					name: "work",
					dir: workDir,
				},
				{
					id: "claude-synth-work",
					provider: "claude",
					name: "work-alias",
					dir: workDir,
				},
				{
					id: "acc-synth-personal",
					provider: "claude",
					name: "personal",
					dir: personalDir,
				},
				{
					id: "acc-synth-unknown",
					provider: "claude",
					name: "sandbox",
					dir: unknownDir,
				},
			],
			activeAccounts: { claude: "claude-synth-work" },
		});

		render(<UsageBadge />);
		fireEvent.click(await screen.findByLabelText(CLAUDE_METER));

		// Popover header clarifies local computer scope before opening the menu.
		expect(
			screen.getByText(t("usage.account.selectedOnThisComputer")),
		).toBeTruthy();

		await openAccountMenu("Claude");

		// Open menu explains local scope, project overrides, limits, and existing agents unchanged.
		expect(
			await screen.findByText(t("usage.account.selectionScopeNote")),
		).toBeTruthy();

		await waitFor(() => {
			const rows = [
				...document.querySelectorAll(
					'[data-slot="claude-subscription-usage"]',
				),
			];
			expect(rows).toHaveLength(4);
			// Confirmed signed-out entry stands at the end, even though it appeared first in store.accounts.
			expect(rows[3]?.getAttribute("data-signed-out")).toBe("true");
		});

		// Active alias is retained as checked and shows full weekly limit first in warning tone.
		const activeRow = screen.getByRole("menuitemradio", {
			name: "Claude Code alex@example.com · work-alias",
		});
		expect(activeRow.getAttribute("aria-checked")).toBe("true");
		expect(
			activeRow.querySelector('[data-slot="account-menu-secondary"]')
				?.textContent,
		).toBe("work-alias");
		const firstLine = activeRow.querySelector(
			'[data-slot="account-menu-detail"]',
		);
		expect(firstLine?.textContent).toContain("100%");
		expect(firstLine?.querySelector(".text-status-warn")?.textContent).toBeTruthy();
		expect(firstLine?.querySelector(".whitespace-nowrap")?.textContent).toBeTruthy();

		// Different workspace and unknown identity stay separate and distinguished via secondary.
		const personalRow = screen.getByRole("menuitemradio", {
			name: "Claude Code alex@example.com · personal",
		});
		expect(
			personalRow.querySelector('[data-slot="account-menu-secondary"]')
				?.textContent,
		).toBe("personal");
		const unknownRow = screen.getByRole("menuitemradio", {
			name: "Claude Code alex@example.com · sandbox",
		});
		expect(
			unknownRow.querySelector('[data-slot="account-menu-secondary"]')
				?.textContent,
		).toBe("sandbox");

		// Signed-out entry at the end keeps the existing sign-in action.
		const signedOutRow = screen.getByRole("menuitem", {
			name: "Claude Code 로그인 · expired",
		});
		expect(
			signedOutRow.querySelector('[data-slot="account-menu-secondary"]')
				?.textContent,
		).toBe("expired");
		expect(
			signedOutRow.querySelector('[data-slot="account-menu-detail"]')?.className,
		).toContain("text-status-warn");

		// Trigger button also distinguishes the selected account.
		expect(
			document.querySelector('[data-slot="usage-account-trigger-secondary"]')
				?.textContent,
		).toBe("work-alias");

		// The confirmed System login source merged into work-alias is visible directly under "Other logins"
		// (no fold hiding its full limit) and the menu remains scrollable so the last sign-in stays reachable.
		expect(
			screen.getByText(t("usage.account.otherLogins")),
		).toBeTruthy();
		const menuContent = signedOutRow.closest('[data-slot="dropdown-menu-content"]');
		expect(menuContent?.className).toContain("overflow-y-auto");
		expect(menuContent?.className).toContain(
			"max-h-(--radix-dropdown-menu-content-available-height)",
		);
		const altSystemRow = screen.getByRole("menuitem", {
			name: `Claude Code alex@example.com · ${t("agents.account.defaultCli")}`,
		});
		fireEvent.click(altSystemRow);
		expect(useStore.getState().activeAccounts.claude).toBeUndefined();
	});

	it("changes only local selection against a restricted project without moving any existing agent", async () => {
		const workDir = "/accounts/claude-restricted-work";
		const personalDir = "/accounts/claude-restricted-personal";
		mockUsage({});
		accountLoginIdentityMock.mockImplementation(
			(_providerId: string, dir?: string) =>
				Promise.resolve({
					status: "authenticated",
					email:
						dir === workDir
							? "team@example.com"
							: dir === personalDir
								? "team@example.com"
								: null,
					plan: null,
				}),
		);

		const existingAgent = {
			id: "agent-existing-1",
			projectId: "proj-restricted",
			name: "existing-worker",
			provider: "claude" as const,
			status: "running" as const,
			createdAt: 1,
			worktreePath: "/fixture/repo",
			branch: "main",
			sessionId: "session-existing-1",
			sessionKind: "pty" as const,
			accountId: "acc-r-work",
			executionProfile: {
				kind: "credential_reference" as const,
				reference_id: "acc-r-work",
				credential_generation: "gen-r-work",
			},
		};

		useStore.setState({
			accounts: [
				{
					id: "acc-r-work",
					provider: "claude",
					name: "work-only",
					dir: workDir,
				},
				{
					id: "acc-r-personal",
					provider: "claude",
					name: "personal-only",
					dir: personalDir,
				},
			],
			activeAccounts: { claude: "acc-r-work" },
			agents: [existingAgent],
		});

		const restrictedAllowed = {
			providerId: "claude" as const,
			accountId: "acc-r-work",
			providerIdentity: "u-work:org-work",
		};
		const restrictedProject = resolveProjectAccountsRowState({
			projectId: "proj-restricted",
			projectName: "Restricted Repo",
			needsDetailRead: true,
			detail: {
				projectId: "proj-restricted",
				restricted: true,
				accounts: [restrictedAllowed],
				outsideAgents: [],
			},
			readError: undefined,
			isUnreadable: () => false,
		});
		expect(restrictedProject.restricted).toBe(true);
		expect(restrictedProject.outsideAgents).toHaveLength(0);
		expect(
			savedEntryMatchesAccount(restrictedAllowed, {
				providerId: "claude",
				accountId: "acc-r-personal",
				label: "personal-only",
				providerIdentity: "u-work:org-personal",
			}),
		).toBe(false);

		render(<UsageBadge />);
		fireEvent.click(await screen.findByLabelText(CLAUDE_METER));
		await openAccountMenu("Claude");

		const personalRow = await screen.findByRole("menuitemradio", {
			name: "Claude Code team@example.com · personal-only",
		});
		fireEvent.click(personalRow);

		// Local selection updated, while the existing agent stays bound to its original account.
		expect(useStore.getState().activeAccounts.claude).toBe("acc-r-personal");
		const afterAgent = useStore.getState().agents[0];
		expect(afterAgent?.accountId).toBe("acc-r-work");
		expect(afterAgent?.executionProfile).toEqual(existingAgent.executionProfile);
		expect(agentAccount(afterAgent!, false)?.id).toBe("acc-r-work");
	});

	it("keeps ring, readout, active identity, and menu aligned for a unique directory alias and refuses ambiguous folder aliases", async () => {
		rereadLoginIdentity("claude", undefined);
		const now = Math.floor(Date.now() / 1000);
		const uniqueDir = "/accounts/claude-unique-alias";
		const ambigDirA = "/root-a/claude-ambig-alias";
		const ambigDirB = "/root-b/claude-ambig-alias";

		accountLoginIdentityMock.mockImplementation(
			(_providerId: string, dir?: string) =>
				Promise.resolve({
					status: "authenticated",
					email:
						dir === uniqueDir
							? "alias@example.com"
							: dir === ambigDirA
								? "first@example.com"
								: dir === ambigDirB
									? "second@example.com"
									: "system@example.com",
					plan: null,
				}),
		);
		mockUsage(
			{},
			{},
			{
				claudeLogins: [
					servedLogin(null, {
						capturedAt: now - 60,
						source: "check",
						fiveHour: { usedPercent: 11, resetsAt: now + 3_600 },
					}),
					servedLogin("acc-unique-target", {
						capturedAt: now - 60,
						source: "check",
						fiveHour: { usedPercent: 64, resetsAt: now + 3_600 },
					}),
					servedLogin("acc-ambig-a", {
						capturedAt: now - 60,
						source: "check",
						fiveHour: { usedPercent: 72, resetsAt: now + 3_600 },
					}),
				],
			},
		);

		useStore.setState({
			accounts: [
				{
					id: "acc-unique-target",
					provider: "claude",
					name: "unique-profile",
					dir: uniqueDir,
				},
			],
			activeAccounts: { claude: "claude-unique-alias" },
		});

		const uniqueView = render(<UsageBadge />);
		await screen.findByLabelText(CLAUDE_METER);
		// Ring, readout, identity, and checked menu item all agree on the unique directory alias.
		expect(meterRing(CLAUDE_METER).dataset.pct).toBe("64");
		fireEvent.click(screen.getByLabelText(CLAUDE_METER));
		expect(await screen.findByText("alias@example.com")).toBeTruthy();
		expect(
			document.querySelector('[data-slot="usage-popover-limit"]')?.textContent,
		).toContain("64%");
		await openAccountMenu("Claude");
		const checkedUnique = await screen.findByRole("menuitemradio", {
			name: "Claude Code alias@example.com",
		});
		expect(checkedUnique.getAttribute("aria-checked")).toBe("true");
		uniqueView.unmount();

		// Ambiguous folder basename must never pick the first matching profile.
		useStore.setState({
			accounts: [
				{ id: "acc-ambig-a", provider: "claude", name: "ambig-a", dir: ambigDirA },
				{ id: "acc-ambig-b", provider: "claude", name: "ambig-b", dir: ambigDirB },
			],
			activeAccounts: { claude: "claude-ambig-alias" },
		});
		render(<UsageBadge />);
		await screen.findByLabelText(CLAUDE_METER);
		expect(meterRing(CLAUDE_METER).dataset.pct).toBe("11");
		fireEvent.click(screen.getByLabelText(CLAUDE_METER));
		expect(await screen.findByText("system@example.com")).toBeTruthy();
		expect(
			document.querySelector('[data-slot="usage-popover-limit"]')?.textContent,
		).toContain("11%");
		await openAccountMenu("Claude");
		const checkedSystem = await screen.findByRole("menuitemradio", {
			name: "Claude Code system@example.com",
		});
		expect(checkedSystem.getAttribute("aria-checked")).toBe("true");
	});

	it.each(["reopening the menu", "focusing the window"])(
		"recognizes an external Claude sign-in after %s without closing the popover",
		async (action) => {
			rereadLoginIdentity("claude", undefined);
			mockUsage({});
			seedAccounts([{ id: "other", provider: "claude", name: "external-test" }]);
			let signedIn = false;
			accountLoginIdentityMock.mockImplementation(async (_provider: string, dir?: string) =>
				dir || signedIn
					? { status: "authenticated", email: dir ? null : "external@example.com", plan: null }
					: { status: "unauthenticated", email: "before@example.com", plan: null },
			);
			render(<UsageBadge />);
			fireEvent.click(await screen.findByLabelText(CLAUDE_METER));
			expect(await screen.findByText("before@example.com")).toBeTruthy();
			await openAccountMenu("Claude");
			const signIn = { name: `Claude Code 로그인 · ${t("agents.account.defaultCli")}` };
			expect(await screen.findByRole("menuitem", signIn)).toBeTruthy();
			signedIn = true;
			if (action === "reopening the menu") {
				fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
				await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
				await openAccountMenu("Claude");
			} else {
				act(() => void window.dispatchEvent(new Event("focus")));
			}
			const active = await screen.findByRole("menuitemradio", { name: "Claude Code external@example.com" });
			expect(active.getAttribute("aria-checked")).toBe("true");
			expect(screen.queryByRole("menuitem", signIn)).toBeNull();
			expect(screen.queryByText("before@example.com")).toBeNull();
			expect(useStore.getState().activeAccounts.claude).toBeUndefined();
		},
	);

	it("keeps a confirmed Claude sign-out actionable when it is the only login", async () => {
		rereadLoginIdentity("claude", undefined);
		mockUsage({});
		seedAccounts([]);
		accountLoginIdentityMock.mockResolvedValue({ status: "unauthenticated", email: null, plan: null });
		render(<UsageBadge />);
		fireEvent.click(await screen.findByLabelText(CLAUDE_METER));
		fireEvent.click(await screen.findByRole("button", {
			name: `Claude Code 로그인 · ${t("agents.account.defaultCli")}`,
		}));
		expect(openStartSignIn).toHaveBeenCalledExactlyOnceWith({
			kind: "command",
			command: providerLoginCmd("claude", undefined),
		});
	});

	it("offers the existing sign-in action when System login is the only login and confirmed signed out", async () => {
		rereadLoginIdentity("codex", undefined);
		mockUsage({});
		accountLoginIdentityMock.mockResolvedValue({
			status: "unauthenticated",
			email: null,
			plan: null,
		});
		seedAccounts([], {});
		render(<UsageBadge />);
		fireEvent.click(await screen.findByLabelText(CODEX_METER));

		const signInButton = await screen.findByRole("button", {
			name: `Codex 로그인 · ${t("agents.account.defaultCli")}`,
		});
		expect(
			signInButton.querySelector('[data-slot="account-menu-detail"]')?.className,
		).toContain("text-status-warn");
		fireEvent.click(signInButton);
		expect(openStartSignIn).toHaveBeenCalledExactlyOnceWith({
			kind: "command",
			command: providerLoginCmd("codex", undefined),
		});
		expect(
			await screen.findByRole("dialog", {
				name: `Codex 로그인 · ${t("agents.account.defaultCli")}`,
			}),
		).toBeTruthy();
	});

	it("updates the trigger to the refreshed activeIdentity after signing in while the menu is closed, even if a later refresh fails", async () => {
		const dir = "/accounts/claude-resignin-active";
		mockUsage({});
		accountLoginIdentityMock.mockImplementation(
			(_providerId: string, requested?: string) =>
				Promise.resolve(
					requested === dir
						? {
								status: "unauthenticated",
								email: "old@example.com",
								plan: null,
							}
						: { status: "authenticated", email: "sys@example.com", plan: null },
				),
		);
		useStore.setState({
			accounts: [{ id: "acc-resignin", provider: "claude", name: "resignin", dir }],
			activeAccounts: { claude: "acc-resignin" },
		});

		render(<UsageBadge />);
		fireEvent.click(await screen.findByLabelText(CLAUDE_METER));
		expect(await screen.findByText("old@example.com")).toBeTruthy();

		// Open menu so useLoginIdentities retains the pre-sign-in snapshot, then click Sign in (menu closes).
		await openAccountMenu("Claude");
		const signInItem = await screen.findByRole("menuitem", {
			name: "Claude Code 로그인 · resignin",
		});
		fireEvent.click(signInItem);
		await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());

		// Sign-in finishes: parent useLoginIdentity refreshes to the new login while the menu remains closed.
		accountLoginIdentityMock.mockImplementation(
			(_providerId: string, requested?: string) =>
				Promise.resolve(
					requested === dir
						? {
								status: "authenticated",
								email: "new@example.com",
								plan: "Pro",
							}
						: { status: "authenticated", email: "sys@example.com", plan: null },
				),
		);
		act(() => clearLoginIdentityCache("claude", dir));

		await waitFor(() => expect(screen.getByText("new@example.com")).toBeTruthy());
		expect(screen.getByText("Pro")).toBeTruthy();
		expect(screen.queryByText("old@example.com")).toBeNull();

		// If a subsequent invalidation refresh fails, the old snapshot never returns to mask activeIdentity.
		accountLoginIdentityMock.mockImplementation(
			(_providerId: string, requested?: string) =>
				requested === dir
					? Promise.reject(new Error("read failed"))
					: Promise.resolve({ status: "authenticated", email: "sys@example.com", plan: null }),
		);
		act(() => clearLoginIdentityCache("claude", dir));
		await waitFor(() => expect(screen.getByText("resignin")).toBeTruthy());
		expect(screen.queryByText("old@example.com")).toBeNull();
	});
});
