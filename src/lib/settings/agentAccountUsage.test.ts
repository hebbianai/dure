import { it, expect } from "vitest";
import { accountAttention, accountUsageSummary, agentAccountUsage } from "./agentAccountUsage";
import { servedLogin } from "@/test/loginUsageFixture";
import { parseLoginUsage } from "@/lib/usage/registeredLoginUsage";
import { setLang } from "@/lib/i18n";
const now = 1_800_000_000;
const reading = (data: Parameters<typeof servedLogin>[1]) => ({
	signedIn: true,
	usage: parseLoginUsage(servedLogin("desk", data).usage),
});
it("separates missing and reset readings from known room", () => {
	setLang("en");
	const use = (resetsAt: number) =>
		agentAccountUsage("claude", "desk", now, null, reading({ capturedAt: now - 60, fiveHour: { usedPercent: 32, resetsAt } }));
	const rows = [...Array(7).fill(use(now + 60)), use(now - 1), use(now - 1), agentAccountUsage("claude", "desk", now, null)].map(
		(use) => ({ blocked: false, use }),
	);
	expect(accountUsageSummary(rows, undefined)).toBe("7 with room, 3 not checked yet");
});
it("does not label loading or windowless observations as unread", () => {
	expect(agentAccountUsage("claude", "desk", now)).toBeUndefined();
	expect(agentAccountUsage("claude", "desk", now, null, reading({ capturedAt: now - 5 }))).toBeUndefined();
});
it("uses the selected model's quota group to decide whether an account is full", () => {
	const seen = reading({
		capturedAt: now - 60,
		groupWindows: [
			{ group: "Gemini", window: "5h", usedPercent: 100, resetsAt: now + 300 },
			{ group: "Claude", window: "5h", usedPercent: 10, resetsAt: now + 300 },
		],
	});
	expect(agentAccountUsage("antigravity", "desk", now, null, seen, "gemini-pro")?.full).toBe(true);
	const claude = agentAccountUsage("antigravity", "desk", now, null, seen, "claude-opus");
	expect(claude?.full).toBe(false);
	// The group with room places it among the accounts, not the full one.
	expect(claude?.used).toBe(10);
});

it("places an account by the fullest share its rows show when limits are not per group", () => {
	const none = {
		input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0,
		usedPercent: null, usedPercentWeekly: null, resetsAt: null, weeklyResetsAt: null, rateLimits: [],
	};
	const login = servedLogin("desk", {
		capturedAt: now - 60,
		separateLimits: [
			{ name: "Spark", fiveHour: { usedPercent: 10, resetsAt: now + 300 }, weekly: { usedPercent: 60, resetsAt: now + 600 } },
		],
	});
	const use = agentAccountUsage("codex", "desk", now, { claude: none, codex: none, codexAccounts: [], codexLogins: [login] });
	expect(use?.lines.map(({ pct }) => pct)).toEqual([60]);
	expect(use?.used).toBe(60);
});

it("does not infer remaining room from a weekly reading after its short window reset", () => {
	const mixed = reading({
		capturedAt: now - 60,
		fiveHour: { usedPercent: 100, resetsAt: now - 5 },
		weekly: { usedPercent: 10, resetsAt: now + 600 },
	});
	expect(agentAccountUsage("claude", "desk", now, null, mixed)?.used).toBeLessThan(0);
});

it("marks idle usage unchecked until a new reading arrives, even with no windows", () => {
	setLang("en");
	const lastCheck = { checkedAt: now - 60, error: "claude_usage_login_expired" };
	const login = (capturedAt: number | null) =>
		agentAccountUsage("claude", "desk", now, null, reading({ capturedAt, lastCheck }));
	expect(login(null)?.note?.label).toBe("Not checked yet");
	expect(login(now - 120)?.note?.label).toMatch(/^Not checked since /);
	expect(login(now)?.note).toBeUndefined();
});

it("counts idle accounts without windows as unread without requesting attention", () => {
	setLang("en");
	const use = agentAccountUsage("claude", "desk", now, null, reading({
		capturedAt: null, lastCheck: { checkedAt: now - 10, error: "claude_usage_login_expired" },
	}));
	const rows = [{ blocked: false, use }, { blocked: false, use }];
	expect(accountAttention(rows)).toEqual([]);
	expect(accountUsageSummary(rows, undefined)).toBe("0 with room, 2 not checked yet");
});

it("retains live numbers for an idle account but reports unread usage in the closed row", () => {
	setLang("en");
	const window = { capturedAt: now - 90, fiveHour: { usedPercent: 20, resetsAt: now + 600 } };
	const good = agentAccountUsage("claude", "desk", now, null, reading(window));
	const idle = agentAccountUsage("claude", "desk", now, null, reading({
		...window, lastCheck: { checkedAt: now - 30, error: "claude_usage_login_expired" },
	}));
	const rows = [good, idle].map((use) => ({ blocked: false, use }));
	expect(idle?.lines.map((line) => line.pct)).toEqual([20]);
	expect(accountUsageSummary(rows, undefined)).toBe("1 with room, 1 not checked yet");
	expect(accountUsageSummary([rows[1]], undefined)).toBe("Not checked yet");
	expect(accountUsageSummary([], idle)).toBe("Not checked yet");
	expect(accountUsageSummary([{ blocked: true, use: idle }], undefined)).toBeUndefined();
});

it("keeps only the still-running weekly window when the idle account's short window resets", () => {
	const idle = agentAccountUsage("claude", "desk", now, null, reading({
		capturedAt: now - 300,
		fiveHour: { usedPercent: 100, resetsAt: now - 30 },
		weekly: { usedPercent: 23, resetsAt: now + 600 },
		lastCheck: { checkedAt: now - 60, error: "claude_usage_login_expired" },
	}));
	expect(idle?.lines.map((line) => line.pct)).toEqual([23]);
	expect(idle?.full).toBe(false);
});

it("says when a full account resets in the same form after the dot for both windows", () => {
	setLang("en");
	const line = (window: "fiveHour" | "weekly", resetsAt: number) =>
		agentAccountUsage("claude", "desk", now, null, reading({ capturedAt: now - 60, [window]: { usedPercent: 100, resetsAt } }))
			?.lines[0].label;
	expect(line("fiveHour", now + 3_600)).toBe("At its 5-hour limit · resets in 1 hr");
	expect(line("weekly", now + 2 * 86_400)).toMatch(/^At its weekly limit · resets \w+ at /);
});
