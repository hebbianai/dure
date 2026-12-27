import { afterAll, describe, expect, it } from "vitest";
import { currentLang, setLang, t } from "@/lib/i18n";
import type { AccountLoginUsage, UsageRecentReport } from "@/lib/ipc";
import type { UsageRefreshProvider } from "@/lib/usage/recentUsageClient";
import { servedLogin } from "@/test/loginUsageFixture";
import { usageSurface } from "./providerUsageView";
import { usageHover } from "./usageHover";
import type { ProviderUsage } from "./usageMeter";

const NOW = 1_800_000_000;
const HOUR = 3_600;
const DAY = 24 * HOUR;

const lang = currentLang();
setLang("en");
afterAll(() => setLang(lang));

const tokens: ProviderUsage = {
	input: 1_000,
	output: 500,
	cacheRead: 0,
	cacheWrite: 0,
	total: 1_500,
	usedPercent: null,
	usedPercentWeekly: null,
	resetsAt: null,
	weeklyResetsAt: null,
	rateLimits: [],
};

function hover(
	provider: UsageRefreshProvider,
	logins: Partial<UsageRecentReport>,
	account?: { id: string; name: string },
) {
	const view = usageSurface(provider).view({
		u5: { claude: tokens, codex: tokens, codexAccounts: [], ...logins },
		u24: null,
		working: 0,
		nowSec: NOW,
		account,
		collector: "installed",
		language: "en",
	});
	return { view, ...usageHover(view, "Provider", account?.name) };
}

const claude = (reading: Partial<Parameters<typeof servedLogin>[1]>) =>
	hover("claude", {
		claudeLogins: [
			servedLogin(null, { capturedAt: NOW, source: "check", ...reading }),
		],
	});

describe("the usage ring's hover", () => {
	it("gives each limit a row of its own: name, reset and share, without the source", () => {
		const { heading, groups, spoken } = claude({
			fiveHour: { usedPercent: 51.4, resetsAt: NOW + 2 * HOUR + 27 * 60 },
			weekly: { usedPercent: 43, resetsAt: NOW + 3 * DAY + HOUR },
		});
		expect(heading).toBe("Provider");
		expect(groups).toEqual([
			{
				name: undefined,
				facts: [
					{
						id: "claude-5h",
						label: "5-hour limit",
						detail: "in 2 hr",
						value: "51% used",
						share: { pct: 51.4, reached: false },
					},
					{
						id: "claude-weekly",
						label: "Weekly · All models",
						detail: "in 3 days",
						value: "43% used",
						share: { pct: 43, reached: false },
					},
				],
			},
		]);
		expect(spoken).toHaveLength(2);
		expect(spoken[0]).toBe(
			"5-hour limit, 51% used, Resets in 2 hr 27 min",
		);
	});

	it("names a group of models once, over its 5-hour and weekly rows", () => {
		const quota = (
			group: string,
			window: string,
			usedPercent: number,
			resetsAt: number | null,
		) => ({ group, window, usedPercent, resetsAt });
		const login: AccountLoginUsage = servedLogin("acc", {
			capturedAt: NOW,
			source: "check",
			groupWindows: [
				quota("Gemini Models", "5h", 20, NOW + HOUR),
				quota("Gemini Models", "weekly", 51, NOW + 23 * HOUR + 27 * 60),
				quota("Claude and GPT models", "5h", 48, null),
				quota("Claude and GPT models", "weekly", 100, NOW + DAY),
			],
		});
		const { heading, groups } = hover(
			"antigravity",
			{ antigravityLogins: [login] },
			{ id: "acc", name: "work" },
		);
		expect(heading).toBe("Provider · work");
		expect(
			groups.map(({ name, facts }) => [
				name,
				facts.map(({ label, detail, value, share }) => [
					label,
					detail,
					value,
					share?.reached,
				]),
			]),
		).toEqual([
			[
				"Gemini Models",
				[
					["5 hours", "in 1 hr", "20% used", false],
					["Weekly", "in 23 hr", "51% used", false],
				],
			],
			[
				"Claude and GPT models",
				[
					["5 hours", undefined, "48% used", false],
					["Weekly", "in 1 day", "100% used", true],
				],
			],
		]);
	});

	it("keeps one limit of a model in a single row that names the model", () => {
		const { groups } = claude({
			weekly: { usedPercent: 10, resetsAt: null },
			modelWeekly: [{ model: "Fable", usedPercent: 30, resetsAt: null }],
		});
		expect(groups).toHaveLength(1);
		expect(groups[0].name).toBeUndefined();
		expect(groups[0].facts.map(({ label }) => label)).toEqual([
			"Weekly · All models",
			"Weekly · Fable",
		]);
	});

	it("keeps a limit without a reading to one line without a share", () => {
		const { groups } = claude({
			weekly: { usedPercent: 10, resetsAt: NOW + DAY },
			resetWindows: [{ kind: "fiveHour", resetAt: NOW - HOUR }],
		});
		const row = groups[0].facts.find(({ label }) => label === "5-hour limit");
		expect(row).toBeDefined();
		expect(row?.detail).toMatch(/^Reset /);
		expect(row).not.toHaveProperty("value");
		expect(row).not.toHaveProperty("share");
	});

	it("says why there is no limit to show, in the popover's words", () => {
		const { view, groups, spoken } = hover("claude", {});
		expect(view.limits).toEqual([]);
		expect(groups).toEqual([
			{ facts: [{ id: "note", label: t("usage.collector.installedNotice") }] },
		]);
		expect(spoken).toEqual([view.notices[0]]);
	});
});
