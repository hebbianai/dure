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
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type {
	AccountUsageByAgentProvider,
	AccountUsageByAgentSnapshot,
} from "../../../cli/lib/contracts/account-usage-by-agent.mjs";
import { AgentUsageSection } from "@/components/settings/AgentUsageSection";
import { StatsPage } from "@/components/settings/StatsPage";
import { setLang, t } from "@/lib/i18n";
import type { AccountUsageByAgentReadResult } from "@/lib/ipc/dureAccountUsageByAgent";
import type { DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";
import {
	testDureBackendProfile,
	testDureBackendRouteAuthority,
} from "@/test/dureBackendRouteFixtures";
import { useStore } from "@/store";

beforeAll(() => {
	Element.prototype.scrollIntoView = vi.fn();
	Element.prototype.hasPointerCapture = vi.fn(() => false);
	Element.prototype.releasePointerCapture = vi.fn();
});

const usageRecentMock = vi.fn();
const usageStatsMock = vi.fn();
const listProfilesMock = vi.fn();
const readUsageMock = vi.fn();

vi.mock("@tauri-apps/plugin-dialog", () => ({ message: vi.fn() }));
vi.mock("@/lib/ipc", () => ({
	usageRecent: (hours: number) => usageRecentMock(hours),
	usageStats: (...args: unknown[]) => usageStatsMock(...args),
	claudeCollectorStatus: () => Promise.resolve("installed"),
	claudeCollectorInstall: () => Promise.resolve("installed"),
	accountUsageProfilesSync: () => Promise.resolve(),
	accountUsageCheckBehind: () => Promise.resolve(false),
	usageRefresh: () => Promise.resolve({}),
	accountLoginIdentity: () => Promise.resolve({ email: null, plan: null }),
}));
vi.mock("@/lib/ipc/dureBackendProfiles", async (importOriginal) => {
	const actual =
		await importOriginal<typeof import("@/lib/ipc/dureBackendProfiles")>();
	return {
		...actual,
		listDureBackendProfilesIfAny: (...args: unknown[]) =>
			listProfilesMock(...args),
	};
});
vi.mock("@/lib/ipc/dureAccountUsageByAgent", () => ({
	readAccountUsageByAgent: (...args: unknown[]) => readUsageMock(...args),
}));

const HOUR = 3_600_000;
const TO = 1_767_398_400_000;
const FROM = TO - 48 * HOUR;
const PREV_TO = FROM - 1;
const PREV_FROM = FROM - (TO - FROM);

const LOCAL_PROFILE: DureBackendProfileSummary = testDureBackendProfile(
	"local",
	"local",
	{ default: true },
);

const REMOTE_PROFILE: DureBackendProfileSummary = testDureBackendProfile(
	"studio",
	"ssh",
);

const ROUTE = testDureBackendRouteAuthority("backend-local", "local-v1", "local");

function makeSnapshot(
	overrides: Partial<AccountUsageByAgentSnapshot> = {},
): AccountUsageByAgentSnapshot {
	return {
		fromMs: FROM,
		toMs: TO,
		complete: true,
		resumable: false,
		rows: [
			{
				providerId: "claude",
				accountId: "login-primary",
				agentId: "agent-1234567890abcdef",
				agentName: "Finch",
				calls: 4,
				input: 48,
				cached: 4,
				cacheWrite: 4,
				output: 4,
				firstAtMs: FROM + 1000,
				lastAtMs: TO - 1000,
				uncertain: false,
				breakdown: {
					itself: { calls: 1, input: 16, cached: 1, cacheWrite: 1, output: 2 },
					forks: { calls: 3, input: 32, cached: 3, cacheWrite: 3, output: 2 },
					unknown: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
				},
			},
		],
		agents: [
			{
				agentId: "agent-1234567890abcdef",
				agentName: "Finch",
				loginCount: 2,
				uncertain: false,
				models: [
					{
						providerId: "claude",
						model: "model-alpha",
						modelTokens: 60,
						calls: 4,
						input: 48,
						cached: 4,
						cacheWrite: 4,
						output: 4,
						breakdown: {
							itself: { calls: 1, input: 16, cached: 1, cacheWrite: 1, output: 2 },
							forks: { calls: 3, input: 32, cached: 3, cacheWrite: 3, output: 2 },
							unknown: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
						},
					},
				],
			},
		],
		previous: {
			fromMs: PREV_FROM,
			toMs: PREV_TO,
			complete: false,
			resumable: false,
			rows: [],
			agents: [],
		},
		...overrides,
	};
}

beforeEach(() => {
	setLang("en");
	useStore.getState().setInstalledAgents(["claude", "codex"]);
	usageStatsMock.mockResolvedValue({
		claude: {
			input: 0,
			output: 0,
			cacheRead: 0,
			cacheWrite: 0,
			total: 0,
			sessions: 0,
			turns: 0,
			daily: [],
		},
		codex: {
			input: 0,
			output: 0,
			cacheRead: 0,
			cacheWrite: 0,
			total: 0,
			sessions: 0,
			turns: 0,
			daily: [],
		},
	});
	usageRecentMock.mockResolvedValue({
		claude: {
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
		},
		codex: {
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
		},
		codexAccounts: [],
		claudeLogins: [],
	});
	listProfilesMock.mockResolvedValue([LOCAL_PROFILE]);
	readUsageMock.mockResolvedValue({
		kind: "ready",
		snapshot: makeSnapshot(),
		routeAuthority: ROUTE,
		compareSupported: true,
		modelsSupported: true,
	} satisfies AccountUsageByAgentReadResult);
});

afterEach(() => {
	cleanup();
	vi.clearAllMocks();
	setLang("ko");
});

describe("StatsPage Usage by agent disclosure", () => {
	it("stays collapsed on mount and reads backend usage only when opened", async () => {
		render(<StatsPage />);
		await waitFor(() => expect(usageStatsMock).toHaveBeenCalled());

		expect(listProfilesMock).not.toHaveBeenCalled();
		expect(readUsageMock).not.toHaveBeenCalled();

		const summary = screen.getByText(t("settings.stats.byAgent.title"));
		const details = summary.closest("details") as HTMLDetailsElement;
		expect(details.open).toBe(false);

		fireEvent.click(summary);
		await waitFor(() => expect(readUsageMock).toHaveBeenCalledTimes(1));
		expect(await screen.findByText("Finch")).toBeTruthy();
	});
});

describe("AgentUsageSection", () => {
	it("shows em-dash for absent prior entries when previous window is incomplete", async () => {
		render(<AgentUsageSection initialHours={48} />);

		expect(await screen.findByText("Finch")).toBeTruthy();
		expect(
			screen.getByText(
				t("settings.stats.byAgent.incompletePrevious", { span: "48h" }),
			),
		).toBeTruthy();

		const row = document.querySelector(
			'[data-agent-usage-row="agent-1234567890abcdef"]',
		) as HTMLElement;
		expect(within(row).getByText("Previous 48h: —")).toBeTruthy();
		// Compact one-line split is visible while folded; full source table stays folded until opened.
		expect(within(row).getByText("Itself 20 · Its forks 40")).toBeTruthy();
		expect(within(row).queryByRole("table")).toBeNull();
		fireEvent.click(within(row).getByText(t("settings.stats.byAgent.detailToggle")));
		expect(
			await within(row).findByText(t("settings.stats.byAgent.sourcesHeading")),
		).toBeTruthy();
		expect(within(row).getByText("Itself")).toBeTruthy();
		expect(within(row).getByText("Its forks")).toBeTruthy();
		// A source with nothing now or before has no row.
		expect(within(row).queryByText("Unknown")).toBeNull();
		// Older reports without compaction stay unaffected and emit no notices.
		expect(row.querySelector('[data-usage-table="compaction"]')).toBeNull();
	});

	it("renders prior-only rows with em-dash when current window is incomplete and 0 when complete", async () => {
		const priorOnlySnapshot = makeSnapshot({
			complete: false,
			resumable: true,
			rows: [],
			agents: [],
			previous: {
				fromMs: PREV_FROM,
				toMs: PREV_TO,
				complete: true,
				resumable: false,
				rows: [
					{
						providerId: "claude",
						accountId: "login-prev",
						agentId: "agent-9999888877776666",
						agentName: "Sparrow",
						calls: 2,
						input: 30,
						cached: 0,
						cacheWrite: 0,
						output: 10,
						firstAtMs: PREV_FROM + 1000,
						lastAtMs: PREV_TO - 1000,
						uncertain: false,
						breakdown: {
							itself: { calls: 2, input: 30, cached: 0, cacheWrite: 0, output: 10 },
							forks: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
							unknown: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
						},
					},
				],
				agents: [
					{
						agentId: "agent-9999888877776666",
						agentName: "Sparrow",
						loginCount: 1,
						uncertain: false,
						models: [
							{
								providerId: "claude",
								model: "model-alpha",
								modelTokens: 40,
								calls: 2,
								input: 30,
								cached: 0,
								cacheWrite: 0,
								output: 10,
								breakdown: {
									itself: { calls: 2, input: 30, cached: 0, cacheWrite: 0, output: 10 },
									forks: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
									unknown: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
								},
							},
						],
					},
				],
			},
		});
		readUsageMock.mockResolvedValue({
			kind: "ready",
			snapshot: priorOnlySnapshot,
			routeAuthority: ROUTE,
			compareSupported: true,
			modelsSupported: true,
		});

		render(<AgentUsageSection initialHours={48} />);
		expect(await screen.findByText("Sparrow")).toBeTruthy();
		const row = document.querySelector(
			'[data-agent-usage-row="agent-9999888877776666"]',
		) as HTMLElement;
		expect(within(row).getByText("—")).toBeTruthy();
		expect(within(row).getByText(/Previous 48h: 40/)).toBeTruthy();
	});

	it("discards stale responses after switching backend host", async () => {
		listProfilesMock.mockResolvedValue([LOCAL_PROFILE, REMOTE_PROFILE]);
		let resolveLocal!: (value: AccountUsageByAgentReadResult) => void;
		const localPromise = new Promise<AccountUsageByAgentReadResult>((resolve) => {
			resolveLocal = resolve;
		});
		readUsageMock.mockImplementation(({ profileId }: { profileId: string }) => {
			if (profileId === "local") return localPromise;
			return Promise.resolve({
				kind: "ready",
				snapshot: makeSnapshot({
					rows: [
						{
							...makeSnapshot().rows[0],
							agentId: "agent-5555666677778888",
							agentName: "RemoteRobin",
						},
					],
					agents: [
						{
							...makeSnapshot().agents![0],
							agentId: "agent-5555666677778888",
							agentName: "RemoteRobin",
						},
					],
				}),
				routeAuthority: { ...ROUTE, profileId: "studio" },
				compareSupported: true,
				modelsSupported: true,
			});
		});

		render(<AgentUsageSection />);
		await waitFor(() =>
			expect(
				screen.getByRole("combobox", { name: t("settings.stats.byAgent.backend") }),
			).toBeTruthy(),
		);

		fireEvent.click(
			screen.getByRole("combobox", { name: t("settings.stats.byAgent.backend") }),
		);
		fireEvent.click(await screen.findByRole("option", { name: "studio" }));
		expect(await screen.findByText("RemoteRobin")).toBeTruthy();

		// Late response from local must not overwrite studio's list.
		await act(async () => {
			resolveLocal({
				kind: "ready",
				snapshot: makeSnapshot(),
				routeAuthority: ROUTE,
				compareSupported: true,
				modelsSupported: true,
			});
		});

		expect(screen.getByText("RemoteRobin")).toBeTruthy();
		expect(screen.queryByText("Finch")).toBeNull();
	});

	it("shows clear notices for older hosts and retries after regular errors", async () => {
		readUsageMock.mockResolvedValueOnce({ kind: "unsupported" });
		const { unmount } = render(<AgentUsageSection />);
		expect(
			await screen.findByText(t("settings.stats.byAgent.unsupportedHost")),
		).toBeTruthy();
		unmount();

		readUsageMock
			.mockRejectedValueOnce(new Error("backend unreachable"))
			.mockResolvedValueOnce({
				kind: "ready",
				snapshot: makeSnapshot({ agents: undefined, previous: undefined }),
				routeAuthority: ROUTE,
				compareSupported: false,
				modelsSupported: false,
			});
		render(<AgentUsageSection />);
		expect(await screen.findByText(/backend unreachable/)).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: t("common.retry") }));
		expect(
			await screen.findByText(
				t("settings.stats.byAgent.olderCompare", {
					host: t("settings.stats.byAgent.localBackend"),
				}),
			),
		).toBeTruthy();
		expect(screen.getByText("Finch")).toBeTruthy();
	});

	it("keeps listProfiles errors visible and retries profile listing, distinguishing an empty catalog", async () => {
		listProfilesMock
			.mockRejectedValueOnce(new Error("catalog unreadable"))
			.mockResolvedValueOnce([LOCAL_PROFILE]);
		const { unmount } = render(<AgentUsageSection />);

		expect(await screen.findByText(/catalog unreadable/)).toBeTruthy();
		expect(
			screen.queryByText(t("settings.stats.byAgent.noBackend")),
		).toBeNull();

		fireEvent.click(screen.getByRole("button", { name: t("common.retry") }));
		expect(await screen.findByText("Finch")).toBeTruthy();
		expect(listProfilesMock).toHaveBeenCalledTimes(2);
		unmount();

		listProfilesMock.mockResolvedValueOnce([]);
		render(<AgentUsageSection />);
		expect(
			await screen.findByText(t("settings.stats.byAgent.noBackend")),
		).toBeTruthy();
	});

	it("omits the empty-usage claim when the current window is incomplete and shows it when complete", async () => {
		readUsageMock.mockResolvedValueOnce({
			kind: "ready",
			snapshot: makeSnapshot({
				complete: false,
				resumable: true,
				rows: [],
				agents: [],
				previous: undefined,
			}),
			routeAuthority: ROUTE,
			compareSupported: true,
			modelsSupported: true,
		});
		const { unmount } = render(<AgentUsageSection initialHours={24} />);
		expect(
			await screen.findByText(/Couldn't read all of the last 24h/),
		).toBeTruthy();
		expect(
			screen.queryByText(
				t("settings.stats.byAgent.empty", {
					backend: t("settings.stats.byAgent.localBackend"),
					span: "24h",
				}),
			),
		).toBeNull();
		unmount();

		readUsageMock.mockResolvedValueOnce({
			kind: "ready",
			snapshot: makeSnapshot({
				complete: true,
				resumable: false,
				rows: [],
				agents: [],
				previous: undefined,
			}),
			routeAuthority: ROUTE,
			compareSupported: true,
			modelsSupported: true,
		});
		render(<AgentUsageSection initialHours={24} />);
		expect(
			await screen.findByText(
				t("settings.stats.byAgent.empty", {
					backend: t("settings.stats.byAgent.localBackend"),
					span: "24h",
				}),
			),
		).toBeTruthy();
	});

	it("renders per-provider/model compaction detail on demand in both periods with sample coverage and no extra requests", async () => {
		const claude: AccountUsageByAgentProvider = "claude";
		const codex: AccountUsageByAgentProvider = "codex";
		const sonnetCurrent = {
			providerId: claude,
			model: "model-alpha",
			modelTokens: 60,
			calls: 4,
			input: 48,
			cached: 4,
			cacheWrite: 4,
			output: 4,
			breakdown: {
				itself: { calls: 1, input: 16, cached: 1, cacheWrite: 1, output: 2 },
				forks: { calls: 3, input: 32, cached: 3, cacheWrite: 3, output: 2 },
				unknown: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
			},
			compaction: {
				count: 4,
				paired: 3,
				medianBeforeTokens: 245_000,
				medianAfterTokens: 88_000,
				intervals: 3,
				medianIntervalMs: 2_700_000,
				extraIgnoredField: 123,
			},
		};
		const codexZeroCurrent = {
			providerId: codex,
			model: "model-beta",
			modelTokens: 30,
			calls: 2,
			input: 20,
			cached: 5,
			cacheWrite: null,
			output: 5,
			breakdown: {
				itself: { calls: 2, input: 20, cached: 5, cacheWrite: null, output: 5 },
				forks: { calls: 0, input: 0, cached: 0, cacheWrite: null, output: 0 },
				unknown: { calls: 0, input: 0, cached: 0, cacheWrite: null, output: 0 },
			},
		};
		const unknownModelCurrent = {
			providerId: claude,
			model: null,
			modelTokens: null,
			calls: 1,
			input: 10,
			cached: 0,
			cacheWrite: 0,
			output: 2,
			breakdown: {
				itself: { calls: 1, input: 10, cached: 0, cacheWrite: 0, output: 2 },
				forks: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
				unknown: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
			},
		};
		const sonnetPrevious = {
			providerId: claude,
			model: "model-alpha",
			modelTokens: 40,
			calls: 3,
			input: 24,
			cached: 8,
			cacheWrite: 4,
			output: 4,
			breakdown: {
				itself: { calls: 2, input: 16, cached: 6, cacheWrite: 2, output: 3 },
				forks: { calls: 1, input: 8, cached: 2, cacheWrite: 2, output: 1 },
				unknown: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
			},
			compaction: {
				count: 2,
				paired: 0,
				medianBeforeTokens: null,
				medianAfterTokens: null,
				intervals: 1,
				medianIntervalMs: 5_400_000,
			},
		};
		readUsageMock.mockResolvedValueOnce({
			kind: "ready",
			snapshot: makeSnapshot({
				agents: [
					{
						agentId: "agent-1234567890abcdef",
						agentName: "Finch",
						loginCount: 2,
						uncertain: false,
						models: [sonnetCurrent, codexZeroCurrent, unknownModelCurrent],
					},
				],
				previous: {
					fromMs: PREV_FROM,
					toMs: PREV_TO,
					complete: false,
					resumable: false,
					rows: [],
					agents: [
						{
							agentId: "agent-1234567890abcdef",
							agentName: "Finch",
							loginCount: 1,
							uncertain: false,
							models: [sonnetPrevious],
						},
					],
				},
			}),
			routeAuthority: ROUTE,
			compareSupported: true,
			modelsSupported: true,
		});

		render(<AgentUsageSection initialHours={48} />);
		expect(await screen.findByText("Finch")).toBeTruthy();
		expect(readUsageMock).toHaveBeenCalledTimes(1);

		const row = document.querySelector<HTMLElement>(
			'[data-agent-usage-row="agent-1234567890abcdef"]',
		);
		expect(row).not.toBeNull();
		if (!row) throw new Error("Expected Finch row");
		// Compaction detail stays collapsed until opened on demand.
		expect(row.querySelector('[data-usage-table="compaction"]')).toBeNull();

		fireEvent.click(
			within(row).getByText(t("settings.stats.byAgent.detailToggle")),
		);
		expect(
			await within(row).findByText(
				t("settings.stats.byAgent.compactionHeading"),
			),
		).toBeTruthy();
		expect(readUsageMock).toHaveBeenCalledTimes(1);

		const compactionBlock = row.querySelector<HTMLElement>(
			'[data-usage-table="compaction"]',
		);
		expect(compactionBlock).not.toBeNull();
		if (!compactionBlock) throw new Error("Expected compaction block");

		const sonnetRow = compactionBlock.querySelector<HTMLElement>(
			'[data-usage-row="compaction:claude:model-alpha"]',
		);
		expect(sonnetRow).not.toBeNull();
		if (!sonnetRow) throw new Error("Expected sonnet compaction row");
		expect(within(sonnetRow).getByText("4")).toBeTruthy();
		expect(within(sonnetRow).getByText("245k → 88k")).toBeTruthy();
		expect(within(sonnetRow).getByText("from 3 of 4")).toBeTruthy();
		expect(within(sonnetRow).getByText("45 min")).toBeTruthy();
		expect(within(sonnetRow).queryByText(/interval/i)).toBeNull();
		// Never displays a compression ratio or percentage reduction.
		expect(sonnetRow.textContent).not.toMatch(/%|\d\s*[×x]\b/i);

		const sonnetPrevRow = compactionBlock.querySelector<HTMLElement>(
			'[data-usage-row="compaction:claude:model-alpha:previous"]',
		);
		expect(sonnetPrevRow).not.toBeNull();
		if (!sonnetPrevRow) throw new Error("Expected previous sonnet row");
		expect(within(sonnetPrevRow).getByText("2")).toBeTruthy();
		expect(within(sonnetPrevRow).getByText("—")).toBeTruthy();
		expect(within(sonnetPrevRow).queryByText(/paired|from/i)).toBeNull();
		expect(within(sonnetPrevRow).getByText("1 hr 30 min")).toBeTruthy();
		expect(within(sonnetPrevRow).queryByText(/interval/i)).toBeNull();

		// Models with no compaction in either period are hidden from the compaction table.
		expect(
			compactionBlock.querySelector(
				'[data-usage-row="compaction:codex:model-beta"]',
			),
		).toBeNull();
		expect(
			compactionBlock.querySelector(
				'[data-usage-row="compaction:claude:unknown"]',
			),
		).toBeNull();
	});

	it("leaves time between empty for one compaction in a complete period, keeps missing detail as em-dash, and renders Korean compaction copy", async () => {
		setLang("ko");
		const claude: AccountUsageByAgentProvider = "claude";
		const sonnetCurrent = {
			providerId: claude,
			model: "model-alpha",
			modelTokens: 60,
			calls: 4,
			input: 48,
			cached: 4,
			cacheWrite: 4,
			output: 4,
			breakdown: {
				itself: { calls: 4, input: 48, cached: 4, cacheWrite: 4, output: 4 },
				forks: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
				unknown: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
			},
			compaction: {
				count: 1,
				paired: 1,
				medianBeforeTokens: 180_000,
				medianAfterTokens: 64_000,
				intervals: 0,
				medianIntervalMs: null,
			},
		};
		const partialCurrent = {
			providerId: claude,
			model: "model-partial",
			modelTokens: 80,
			calls: 6,
			input: 60,
			cached: 8,
			cacheWrite: 6,
			output: 6,
			breakdown: {
				itself: { calls: 6, input: 60, cached: 8, cacheWrite: 6, output: 6 },
				forks: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
				unknown: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
			},
			compaction: {
				count: 2,
				paired: 1,
				medianBeforeTokens: 160_000,
				medianAfterTokens: 80_000,
				intervals: 1,
				medianIntervalMs: 2_700_000,
			},
		};
		readUsageMock.mockResolvedValueOnce({
			kind: "ready",
			snapshot: makeSnapshot({
				agents: [
					{
						agentId: "agent-1234567890abcdef",
						agentName: "Finch",
						loginCount: 1,
						uncertain: false,
						models: [sonnetCurrent, partialCurrent],
					},
				],
				previous: {
					fromMs: PREV_FROM,
					toMs: PREV_TO,
					complete: true,
					resumable: false,
					rows: [],
					agents: [],
				},
			}),
			routeAuthority: ROUTE,
			compareSupported: true,
			modelsSupported: true,
		});

		render(
			<AgentUsageSection
				initialHours={24}
				defaultExpandedAgentKeys={["agent-1234567890abcdef"]}
			/>,
		);
		expect(await screen.findByText("Finch")).toBeTruthy();

		const compactionBlock = document.querySelector<HTMLElement>(
			'[data-usage-table="compaction"]',
		);
		expect(compactionBlock).not.toBeNull();
		if (!compactionBlock) throw new Error("Expected compaction block");
		expect(within(compactionBlock).getByText("압축")).toBeTruthy();
		expect(within(compactionBlock).getByText("압축 횟수")).toBeTruthy();
		expect(within(compactionBlock).getByText("압축 전후 입력 토큰")).toBeTruthy();
		expect(within(compactionBlock).getByText("압축 간격")).toBeTruthy();
		expect(
			within(compactionBlock).getByText(
				"입력 토큰 수와 압축 간격은 중앙값입니다. 압축 후 첫 요청에는 새 작업이, 간격에는 대기 시간이 포함될 수 있습니다.",
			),
		).toBeTruthy();

		const currentRow = compactionBlock.querySelector<HTMLElement>(
			'[data-usage-row="compaction:claude:model-alpha"]',
		);
		expect(currentRow).not.toBeNull();
		if (!currentRow) throw new Error("Expected current row");
		expect(within(currentRow).getByText("180k → 64k")).toBeTruthy();
		// All compactions paired -> no coverage qualifier; 1 compaction in a complete period -> empty time between cell.
		expect(within(currentRow).queryByText(/기준|쌍|간격/)).toBeNull();
		const cells = currentRow.querySelectorAll("td");
		expect(cells[3]?.textContent).toBe("");

		const partialRow = compactionBlock.querySelector<HTMLElement>(
			'[data-usage-row="compaction:claude:model-partial"]',
		);
		expect(partialRow).not.toBeNull();
		if (!partialRow) throw new Error("Expected partial row");
		expect(within(partialRow).getByText("160k → 80k")).toBeTruthy();
		expect(within(partialRow).getByText("2회 중 1회 기준")).toBeTruthy();
		expect(within(partialRow).getByText("45분")).toBeTruthy();

		// Missing compaction detail stays — (never inferred zero), even when previous is complete.
		const prevRow = compactionBlock.querySelector<HTMLElement>(
			'[data-usage-row="compaction:claude:model-alpha:previous"]',
		);
		expect(prevRow).not.toBeNull();
		if (!prevRow) throw new Error("Expected previous row");
		expect(within(prevRow).queryByText("0")).toBeNull();
		expect(within(prevRow).getAllByText("—")).toHaveLength(3);
	});
});
