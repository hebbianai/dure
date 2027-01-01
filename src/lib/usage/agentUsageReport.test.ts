import { describe, expect, it } from "vitest";
import {
	type AccountUsageByAgentProvider,
	type AccountUsageByAgentSnapshot,
	accountUsageForkShare,
	accountUsageModelShare,
	accountUsageTokens,
	parseAccountUsageByAgentSnapshot,
} from "../../../cli/lib/contracts/account-usage-by-agent.mjs";
import {
	buildAgentUsageReport,
	formatCompactionElapsedMs,
	missingWindowMetric,
} from "./agentUsageReport";

const HOUR = 3_600_000;
const TO = 1_767_398_400_000;
const FROM = TO - 48 * HOUR;
const PREV_TO = FROM - 1;
const PREV_FROM = FROM - (TO - FROM);

function breakdown(
	itself: [number, number, number, number | null, number],
	forks: [number, number, number, number | null, number] = [0, 0, 0, itself[3] === null ? null : 0, 0],
	unknown: [number, number, number, number | null, number] = [0, 0, 0, itself[3] === null ? null : 0, 0],
) {
	const pack = (t: [number, number, number, number | null, number]) => ({
		calls: t[0],
		input: t[1],
		cached: t[2],
		cacheWrite: t[3],
		output: t[4],
	});
	const i = pack(itself);
	const f = pack(forks);
	const u = pack(unknown);
	const cacheWrite =
		i.cacheWrite === null ? null : i.cacheWrite + (f.cacheWrite ?? 0) + (u.cacheWrite ?? 0);
	return {
		calls: i.calls + f.calls + u.calls,
		input: i.input + f.input + u.input,
		cached: i.cached + f.cached + u.cached,
		cacheWrite,
		output: i.output + f.output + u.output,
		breakdown: { itself: i, forks: f, unknown: u },
	};
}

describe("buildAgentUsageReport", () => {
	it("computes the same model and fork shares as the CLI contract across logins", () => {
		const finchModel = {
			providerId: "claude" as const,
			model: "model-alpha",
			modelTokens: 100,
			...breakdown([1, 16, 1, 1, 2], [3, 32, 3, 3, 2]),
		};
		const wrenModel = {
			providerId: "claude" as const,
			model: "model-alpha",
			modelTokens: 100,
			...breakdown([2, 30, 4, 2, 4]),
		};
		const raw = {
			schemaVersion: 1,
			fromMs: FROM,
			toMs: TO,
			complete: true,
			resumable: false,
			rows: [
				{
					providerId: "claude",
					accountId: "login-a",
					agentId: "agent-1234567890abcdef",
					agentName: "Finch",
					...breakdown([1, 16, 1, 1, 2]),
					firstAtMs: FROM + 100,
					lastAtMs: TO - 100,
					uncertain: false,
				},
				{
					providerId: "claude",
					accountId: "login-b",
					agentId: "agent-1234567890abcdef",
					agentName: "Finch",
					...breakdown([0, 0, 0, 0, 0], [3, 32, 3, 3, 2]),
					firstAtMs: FROM + 200,
					lastAtMs: TO - 50,
					uncertain: false,
				},
				{
					providerId: "claude",
					accountId: "login-a",
					agentId: "agent-fedcba9876543210",
					agentName: "Wren",
					...breakdown([2, 30, 4, 2, 4]),
					firstAtMs: FROM + 300,
					lastAtMs: TO - 20,
					uncertain: false,
				},
			],
			agents: [
				{
					agentId: "agent-1234567890abcdef",
					agentName: "Finch",
					loginCount: 2,
					uncertain: false,
					models: [finchModel],
				},
				{
					agentId: "agent-fedcba9876543210",
					agentName: "Wren",
					loginCount: 1,
					uncertain: false,
					models: [wrenModel],
				},
			],
		};

		const snapshot = parseAccountUsageByAgentSnapshot(raw, { models: "optional" });
		expect(snapshot).not.toBeNull();
		const report = buildAgentUsageReport(snapshot as AccountUsageByAgentSnapshot);
		expect(report.agents).toHaveLength(2);

		const finch = report.agents[0];
		expect(finch.agentName).toBe("Finch");
		expect(finch.shortId).toBe("12345678");
		expect(finch.knownLoginCount).toBe(2);
		expect(finch.hasSplit).toBe(true);
		expect(finch.current?.totalTokens).toBe(accountUsageTokens(finchModel));
		expect(finch.models[0].currentModelShare).toBeCloseTo(
			accountUsageModelShare(finchModel, true) ?? -1,
		);
		expect(finch.models[0].currentForkShare).toBeCloseTo(
			accountUsageForkShare(finchModel, true) ?? -1,
		);
		expect(finch.models[0].currentModelShare).toBeCloseTo(0.6);
		expect(finch.models[0].currentForkShare).toBeCloseTo(40 / 60);
		expect(finch.logins).toHaveLength(2);
	});

	it("handles complete current + incomplete previous (48h case) and withholds prior shares", () => {
		const curr = {
			providerId: "claude" as const,
			model: "model-alpha",
			modelTokens: 60,
			...breakdown([1, 16, 1, 1, 2], [3, 32, 3, 3, 2]),
		};
		const prev = {
			providerId: "claude" as const,
			model: "model-alpha",
			modelTokens: 20,
			...breakdown([1, 10, 4, 2, 4]),
		};
		const snapshot: AccountUsageByAgentSnapshot = {
			fromMs: FROM,
			toMs: TO,
			complete: true,
			resumable: false,
			rows: [
				{
					providerId: "claude",
					accountId: "login-a",
					agentId: "agent-1234567890abcdef",
					agentName: "Finch",
					...breakdown([1, 16, 1, 1, 2], [3, 32, 3, 3, 2]),
					firstAtMs: FROM + 100,
					lastAtMs: TO - 100,
					uncertain: false,
				},
			],
			agents: [
				{
					agentId: "agent-1234567890abcdef",
					agentName: "Finch",
					loginCount: 1,
					uncertain: false,
					models: [curr],
				},
			],
			previous: {
				fromMs: PREV_FROM,
				toMs: PREV_TO,
				complete: false,
				resumable: false,
				rows: [
					{
						providerId: "claude",
						accountId: "login-a",
						agentId: "agent-1234567890abcdef",
						agentName: "Finch",
						...breakdown([1, 10, 4, 2, 4]),
						firstAtMs: PREV_FROM + 100,
						lastAtMs: PREV_TO - 100,
						uncertain: false,
					},
				],
				agents: [
					{
						agentId: "agent-1234567890abcdef",
						agentName: "Finch",
						loginCount: 1,
						uncertain: false,
						models: [prev],
					},
				],
			},
		};

		const report = buildAgentUsageReport(snapshot);
		expect(report.currentComplete).toBe(true);
		expect(report.previousComplete).toBe(false);
		expect(report.agents[0].models[0].currentModelShare).toBe(1);
		expect(report.agents[0].models[0].currentForkShare).toBeCloseTo(40 / 60);
		expect(report.agents[0].models[0].previousModelShare).toBeNull();
		expect(report.agents[0].models[0].previousForkShare).toBeNull();
		expect(missingWindowMetric(false)).toBe("unavailable");
		expect(missingWindowMetric(true)).toBe("zero");
	});

	it("handles incomplete current + complete previous and keeps prior-only rows", () => {
		const prevModel = {
			providerId: "codex" as const,
			model: "model-beta",
			modelTokens: 50,
			...breakdown([2, 30, 10, null, 10]),
		};
		const snapshot: AccountUsageByAgentSnapshot = {
			fromMs: FROM,
			toMs: TO,
			complete: false,
			resumable: true,
			rows: [
				{
					providerId: "codex",
					accountId: null,
					agentId: null,
					agentName: null,
					...breakdown([1, 5, 0, null, 5], [0, 0, 0, null, 0], [1, 5, 0, null, 5]),
					firstAtMs: FROM + 100,
					lastAtMs: TO - 100,
					uncertain: true,
				},
			],
			agents: [
				{
					agentId: null,
					agentName: null,
					loginCount: 0,
					uncertain: true,
					models: [
						{
							providerId: "codex",
							model: null,
							modelTokens: null,
							...breakdown([1, 5, 0, null, 5], [0, 0, 0, null, 0], [1, 5, 0, null, 5]),
						},
					],
				},
			],
			previous: {
				fromMs: PREV_FROM,
				toMs: PREV_TO,
				complete: true,
				resumable: false,
				rows: [
					{
						providerId: "codex",
						accountId: "login-prev",
						agentId: "agent-aaaa1111bbbb2222",
						agentName: "PriorOnly",
						...breakdown([2, 30, 10, null, 10]),
						firstAtMs: PREV_FROM + 100,
						lastAtMs: PREV_TO - 100,
						uncertain: false,
					},
				],
				agents: [
					{
						agentId: "agent-aaaa1111bbbb2222",
						agentName: "PriorOnly",
						loginCount: 1,
						uncertain: false,
						models: [prevModel],
					},
				],
			},
		};

		const report = buildAgentUsageReport(snapshot);
		expect(report.currentComplete).toBe(false);
		expect(report.previousComplete).toBe(true);
		expect(report.hasUncertain).toBe(true);
		const priorOnly = report.agents.find((a) => a.agentName === "PriorOnly");
		expect(priorOnly).toBeDefined();
		expect(priorOnly?.current).toBeNull();
		expect(priorOnly?.previous?.totalTokens).toBe(50);
		expect(priorOnly?.previous?.cacheWrite).toBeNull();
		expect(priorOnly?.models[0].previousModelShare).toBe(1);
		expect(priorOnly?.models[0].currentModelShare).toBeNull();

		const unattributed = report.agents.find((a) => a.agentId === null);
		expect(unattributed?.uncertain).toBe(true);
		expect(unattributed?.models[0].model).toBeNull();
		expect(unattributed?.models[0].currentModelShare).toBeNull();
		expect(unattributed?.models[0].currentForkShare).toBeNull();
	});

	it("groups rows by agent and disambiguates duplicate names when models.v1 is absent", () => {
		const snapshot: AccountUsageByAgentSnapshot = {
			fromMs: FROM,
			toMs: TO,
			complete: true,
			resumable: false,
			rows: [
				{
					providerId: "claude",
					accountId: "login-1",
					agentId: "agent-12345678aaaa1111",
					agentName: "Lead",
					...breakdown([1, 10, 0, 2, 3], [2, 20, 0, 4, 6]),
					firstAtMs: FROM + 10,
					lastAtMs: TO - 10,
					uncertain: false,
				},
				{
					providerId: "claude",
					accountId: "login-2",
					agentId: "agent-12345678bbbb2222",
					agentName: "Lead",
					...breakdown([1, 5, 0, 1, 2]),
					firstAtMs: FROM + 20,
					lastAtMs: TO - 20,
					uncertain: false,
				},
			],
		};

		const report = buildAgentUsageReport(snapshot, {
			compareSupported: true,
			modelsSupported: false,
		});
		expect(report.modelsSupported).toBe(false);
		expect(report.agents).toHaveLength(2);
		expect(report.agents[0].shortId).toBe("12345678a");
		expect(report.agents[1].shortId).toBe("12345678b");
		expect(report.agents[0].hasSplit).toBe(true);
		expect(report.agents[0].models).toEqual([]);
		expect(report.agents[0].logins).toHaveLength(1);
	});

	it("keeps older reports without compaction unaffected", () => {
		const claude: AccountUsageByAgentProvider = "claude";
		const model = {
			providerId: claude,
			model: "model-alpha",
			modelTokens: 60,
			...breakdown([4, 48, 4, 4, 4]),
		};
		const snapshot: AccountUsageByAgentSnapshot = {
			fromMs: FROM,
			toMs: TO,
			complete: true,
			resumable: false,
			rows: [
				{
					providerId: claude,
					accountId: "login-a",
					agentId: "agent-1234567890abcdef",
					agentName: "Finch",
					...breakdown([4, 48, 4, 4, 4]),
					firstAtMs: FROM + 100,
					lastAtMs: TO - 100,
					uncertain: false,
				},
			],
			agents: [
				{
					agentId: "agent-1234567890abcdef",
					agentName: "Finch",
					loginCount: 1,
					uncertain: false,
					models: [model],
				},
			],
		};

		const report = buildAgentUsageReport(snapshot);
		expect(report.agents[0].models[0].currentCompaction).toBeNull();
		expect(report.agents[0].models[0].previousCompaction).toBeNull();
	});

	it("carries per-model compaction in both periods from the shared parser and keeps missing detail null", () => {
		const raw = {
			schemaVersion: 1,
			fromMs: FROM,
			toMs: TO,
			complete: true,
			resumable: false,
			rows: [
				{
					providerId: "claude",
					accountId: "login-a",
					agentId: "agent-1234567890abcdef",
					agentName: "Finch",
					...breakdown([4, 48, 4, 4, 4]),
					firstAtMs: FROM + 100,
					lastAtMs: TO - 100,
					uncertain: false,
				},
			],
			agents: [
				{
					agentId: "agent-1234567890abcdef",
					agentName: "Finch",
					loginCount: 1,
					uncertain: false,
					models: [
						{
							providerId: "claude",
							model: "model-alpha",
							modelTokens: 60,
							...breakdown([4, 48, 4, 4, 4]),
							compaction: {
								count: 4,
								paired: 3,
								medianBeforeTokens: 245_000,
								medianAfterTokens: 88_000,
								intervals: 3,
								medianIntervalMs: 2_700_000,
								futureExtraField: "ignored",
							},
						},
						{
							providerId: "codex",
							model: "model-beta",
							modelTokens: 40,
							...breakdown([2, 20, 10, null, 10]),
						},
					],
				},
			],
			previous: {
				fromMs: PREV_FROM,
				toMs: PREV_TO,
				complete: true,
				resumable: false,
				rows: [
					{
						providerId: "claude",
						accountId: "login-a",
						agentId: "agent-1234567890abcdef",
						agentName: "Finch",
						...breakdown([3, 36, 12, 6, 6]),
						firstAtMs: PREV_FROM + 100,
						lastAtMs: PREV_TO - 100,
						uncertain: false,
					},
				],
				agents: [
					{
						agentId: "agent-1234567890abcdef",
						agentName: "Finch",
						loginCount: 1,
						uncertain: false,
						models: [
							{
								providerId: "claude",
								model: "model-alpha",
								modelTokens: 60,
								...breakdown([3, 36, 12, 6, 6]),
								compaction: {
									count: 2,
									paired: 0,
									medianBeforeTokens: null,
									medianAfterTokens: null,
									intervals: 1,
									medianIntervalMs: 5_400_000,
								},
							},
						],
					},
				],
			},
		};

		const snapshot = parseAccountUsageByAgentSnapshot(raw, {
			compare: true,
			models: "optional",
		});
		expect(snapshot).not.toBeNull();
		if (!snapshot) throw new Error("Expected parsed snapshot");
		const report = buildAgentUsageReport(snapshot);
		const finch = report.agents[0];

		const sonnet = finch.models.find((m) => m.model === "model-alpha");
		expect(sonnet?.currentCompaction).toEqual({
			count: 4,
			paired: 3,
			medianBeforeTokens: 245_000,
			medianAfterTokens: 88_000,
			intervals: 3,
			medianIntervalMs: 2_700_000,
		});
		expect(sonnet?.previousCompaction).toEqual({
			count: 2,
			paired: 0,
			medianBeforeTokens: null,
			medianAfterTokens: null,
			intervals: 1,
			medianIntervalMs: 5_400_000,
		});

		const beta = finch.models.find((m) => m.model === "model-beta");
		expect(beta?.currentCompaction).toBeNull();
		expect(beta?.previous).toBeNull();
		expect(beta?.previousCompaction).toBeNull();
	});
});

describe("formatCompactionElapsedMs", () => {
	it("formats elapsed durations across second, minute, hour, and day boundaries in English and Korean", () => {
		expect(formatCompactionElapsedMs(0, "en")).toBe("0 sec");
		expect(formatCompactionElapsedMs(45_000, "en")).toBe("45 sec");
		expect(formatCompactionElapsedMs(59_600, "en")).toBe("1 min");
		expect(formatCompactionElapsedMs(90_000, "en")).toBe("1 min 30 sec");
		expect(formatCompactionElapsedMs(2_700_000, "en")).toBe("45 min");
		expect(formatCompactionElapsedMs(3_599_600, "en")).toBe("1 hr");
		expect(formatCompactionElapsedMs(5_400_000, "en")).toBe("1 hr 30 min");
		expect(formatCompactionElapsedMs(86_390_000, "en")).toBe("1 day");
		expect(formatCompactionElapsedMs(90_000_000, "en")).toBe("1 day 1 hr");

		expect(formatCompactionElapsedMs(2_700_000, "ko")).toBe("45분");
		expect(formatCompactionElapsedMs(5_400_000, "ko")).toBe("1시간 30분");
		expect(formatCompactionElapsedMs(90_000_000, "ko")).toBe("1일 1시간");
	});
});
