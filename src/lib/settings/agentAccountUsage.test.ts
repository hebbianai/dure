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
	expect(accountUsageSummary(rows, undefined)).toBe("7 have room, 3 not read yet");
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
	expect(agentAccountUsage("antigravity", "desk", now, null, seen, "claude-opus")?.full).toBe(false);
});

it("does not infer remaining room from a weekly reading after its short window reset", () => {
	const mixed = reading({
		capturedAt: now - 60,
		fiveHour: { usedPercent: 100, resetsAt: now - 5 },
		weekly: { usedPercent: 10, resetsAt: now + 600 },
	});
	expect(agentAccountUsage("claude", "desk", now, null, mixed)?.used).toBeLessThan(0);
});

it("reports an expired sign-in with no windows until the next successful read, including on another computer", () => {
	const lastCheck = { checkedAt: now - 60, error: "claude_usage_login_expired" };
	const login = (capturedAt: number | null) =>
		agentAccountUsage("claude", "desk", now, null, reading({ capturedAt, lastCheck }));
	expect(login(null)?.expired).toBe(true);
	expect(login(now - 120)?.expired).toBe(true);
	expect(login(now)?.expired).toBeFalsy();
});

it("names expired sign-ins with no usage windows once without also saying not read yet", () => {
	setLang("en");
	const expired = agentAccountUsage("claude", "desk", now, null, reading({
		capturedAt: null, lastCheck: { checkedAt: now - 10, error: "claude_usage_login_expired" },
	}));
	const rows = [{ blocked: false, use: expired }, { blocked: false, use: expired }];
	expect(accountAttention(rows)).toEqual(["2 sign-ins expired"]);
	expect(accountUsageSummary(rows, undefined)).toBeUndefined();
});

it("never counts expired credentials as room even while their window is current", () => {
	setLang("en");
	const window = { capturedAt: now - 90, fiveHour: { usedPercent: 20, resetsAt: now + 600 } };
	const good = agentAccountUsage("claude", "desk", now, null, reading(window));
	const expired = agentAccountUsage("claude", "desk", now, null, reading({
		...window, lastCheck: { checkedAt: now - 30, error: "claude_usage_login_expired" },
	}));
	const rows = [good, expired].map((use) => ({ blocked: false, use }));
	expect(accountUsageSummary(rows, undefined)).toBe("1 of 2 have room");
	expect(accountUsageSummary([rows[1]], undefined)).toBeUndefined();
	expect(accountUsageSummary([], expired)).toBeUndefined();
});
