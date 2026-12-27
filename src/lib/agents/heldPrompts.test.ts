import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import {
	heldSendersBadge,
	heldSendersLine,
	parseHeldDraft,
	parseHeldPrompts,
} from "./heldPrompts";

describe("parseHeldPrompts", () => {
	const since = 1_700_000_000_000;

	it("reads the distinct count, since when, and who sent the messages", () => {
		expect(
			parseHeldPrompts({
				count: 7,
				sinceUnixMs: since,
				senders: [
					{ agentId: "agent-lead", messages: 3 },
					{ label: "nightly", messages: 2 },
					{ messages: 1 },
					{ decisionAnswer: true, messages: 1 },
				],
			}),
		).toEqual({
			count: 7,
			sinceUnixMs: since,
			senders: [
				{ agentId: "agent-lead", messages: 3 },
				{ label: "nightly", messages: 2 },
				{ messages: 1 },
				{ decisionAnswer: true, messages: 1 },
			],
		});
		expect(parseHeldPrompts({ count: 2, sinceUnixMs: since })).toEqual({
			count: 2,
			sinceUnixMs: since,
		});
	});

	it("reads whether an Enter opened what holds them, and nothing else as that", () => {
		const held = { count: 2, sinceUnixMs: since };
		expect(parseHeldPrompts({ ...held, openedByEnter: true })).toEqual({
			...held,
			openedByEnter: true,
		});
		for (const openedByEnter of [false, "true", 1, null])
			expect(parseHeldPrompts({ ...held, openedByEnter })).toEqual(held);
	});

	it("keeps the count and drops senders a newer or broken Host sent malformed", () => {
		const one = (sender: Record<string, unknown>) => [sender];
		for (const senders of [
			"agent-lead",
			[],
			Array.from({ length: 6 }, () => ({ messages: 1 })),
			one({ messages: 0 }),
			one({ messages: 1.5 }),
			one({ agentId: "agent-lead", label: "lead", messages: 1 }),
			one({ label: "lead", decisionAnswer: true, messages: 1 }),
			one({ decisionAnswer: false, messages: 1 }),
			one({ decisionAnswer: "yes", messages: 1 }),
			one({ label: "", messages: 1 }),
			one({ label: "night\u001b[31m", messages: 1 }),
			one({ label: "사".repeat(86), messages: 1 }),
			one({ agentId: 7, messages: 1 }),
			one({ messages: 7 }),
		]) {
			expect(
				parseHeldPrompts({ count: 6, sinceUnixMs: since, senders }),
				JSON.stringify(senders),
			).toEqual({ count: 6, sinceUnixMs: since });
		}
	});
});

describe("held senders", () => {
	const name = (agentId: string) =>
		agentId === "agent-lead" ? "dure lead" : undefined;

	it("names this app's Agents, quotes labels, calls answers answers, and counts the rest", () => {
		const held = {
			count: 16,
			sinceUnixMs: 0,
			senders: [
				{ agentId: "agent-lead", messages: 8 },
				{ label: "nightly", messages: 3 },
				{ messages: 2 },
				{ decisionAnswer: true as const, messages: 1 },
				{ agentId: "agent-elsewhere", messages: 1 },
			],
		};
		expect(heldSendersBadge(held, name)).toBe(
			t("agents.heldPrompts.badgeSenders", { sender: "dure lead", n: 5 }),
		);
		const count = (sender: string, n: number) =>
			t("agents.heldPrompts.senderCount", { sender, n });
		expect(heldSendersLine(held, name)).toBe(
			t("agents.heldPrompts.from", {
				senders: [
					count("dure lead", 8),
					count(t("agents.heldPrompts.labelSender", { label: "nightly" }), 3),
					count(t("agents.heldPrompts.unknownSender"), 2),
					count(t("agents.heldPrompts.answerSender.one"), 1),
					count(t("agents.heldPrompts.unnamedAgent"), 1),
					t("agents.heldPrompts.otherSenders", { n: 1 }),
				].join(t("agents.heldPrompts.senderSeparator")),
			}),
		);
	});

	it("names a lone sender alone, and says nothing without senders", () => {
		const alone = {
			count: 2,
			sinceUnixMs: 0,
			senders: [{ agentId: "agent-lead", messages: 2 }],
		};
		expect(heldSendersBadge(alone, name)).toBe(
			t("agents.heldPrompts.badgeSender", { sender: "dure lead" }),
		);
		const answers = {
			count: 2,
			sinceUnixMs: 0,
			senders: [{ decisionAnswer: true as const, messages: 2 }],
		};
		const plural = t("agents.heldPrompts.answerSender.other");
		expect(heldSendersBadge(answers, name)).toBe(
			t("agents.heldPrompts.badgeSender", { sender: plural }),
		);
		expect(heldSendersLine(answers, name)).toBe(
			t("agents.heldPrompts.from", {
				senders: t("agents.heldPrompts.senderCount", { sender: plural, n: 2 }),
			}),
		);
		const unnamed = { count: 5, sinceUnixMs: 0 };
		expect(heldSendersBadge(unnamed, name)).toBeUndefined();
		expect(heldSendersLine(unnamed, name)).toBeUndefined();
	});
});

describe("parseHeldDraft", () => {
	it("reads the Host's bounded preview and its revision", () => {
		expect(
			parseHeldDraft({ revision: "12", preview: "fix the flaky test" }),
		).toEqual({
			revision: 12n,
			preview: "fix the flaky test",
		});
		const longest = `${"사".repeat(200)}…`;
		expect(
			parseHeldDraft({ revision: "18446744073709551615", preview: longest }),
		).toEqual({
			revision: 18_446_744_073_709_551_615n,
			preview: longest,
		});
	});

	it("drops anything malformed rather than offering actions on it", () => {
		for (const value of [
			undefined,
			null,
			"text",
			{ revision: "0", preview: "x" },
			{ revision: "012", preview: "x" },
			{ revision: 12, preview: "x" },
			{ revision: "18446744073709551616", preview: "x" },
			{ revision: "12", preview: "" },
			{ revision: "12", preview: "x".repeat(202) },
			{ revision: "12" },
		]) {
			expect(parseHeldDraft(value), JSON.stringify(value)).toBeUndefined();
		}
	});
});
