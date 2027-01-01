import { afterEach, expect, it } from "vitest";
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import { LANGUAGES } from "@/locales/languages";
import {
	loadSenderRows,
	loadSentence,
	loadSenders as senderParts,
} from "./agentLoad";

function loadSenders(fact: Parameters<typeof senderParts>[0]) {
	return senderParts(fact)
		?.map(({ text }) => text)
		.join("");
}

const fact = {
	episode: "one",
	todayCompactionCount: 7,
	todayHeldUpSeconds: 0,
	heldUpSeconds: 0,
	line: "often",
	compactionCount: 7,
	untilMs: 1,
	messageCount: 42,
	senders: [
		{ kind: "agent", name: "roadmap-2662", count: 18 },
		{ kind: "person", count: 11 },
		...[3, 2, 2, 2, 2, 2].map((count, index) => ({
			kind: "agent" as const,
			name: `agent-${index}`,
			count,
		})),
	],
} as const;

afterEach(() => setLang("en"));

it.each(LANGUAGES)(
	"fills the sentence and sender details in $id",
	async ({ id }) => {
		await ensureLangLoaded(id);
		setLang(id);
		const messages = { ...fact, line: "messages", toldAgent: true } as const;
		for (const value of [fact, messages]) {
			const line = loadSentence(value);
			const sources = loadSenders(value);
			expect(line).not.toMatch(/agents\.compaction|[{}]/);
			expect(sources).not.toMatch(/agents\.compaction|[{}]|agent-\d/);
			expect(sources).toContain("roadmap-2662");
			expect(sources).toContain("13");
			expect(line.includes("Dure")).toBe(value === messages);
		}
		for (const value of [
			fact,
			messages,
			{ ...fact, long: true, heldUpSeconds: 4320 },
		]) {
			const bare = loadSentence({ ...value, toldAgent: false });
			expect(bare).not.toContain("Dure");
			expect(loadSentence({ ...value, toldAgent: true })).toContain("Dure");
			expect(loadSentence({ ...value, toldAgent: undefined })).toBe(bare);
		}
		if (id === "en") {
			expect(loadSentence(fact)).toBe(
				"This agent compacted 7 times in the last 3 hours.",
			);
			expect(loadSentence(messages)).toBe(
				"This agent got 42 messages in the last 3 hours. Dure suggested it hand off part of its work.",
			);
		}
		if (id === "ko") {
			expect(
				loadSentence({
					...fact,
					long: true,
					compactionCount: 14,
					heldUpSeconds: 4320,
					toldAgent: true,
				}),
			).toBe(
				"이 에이전트는 최근 3시간 동안 14번, 모두 1시간\u00a012분 동안 압축했습니다. Dure가 일부 작업을 넘기도록 제안했습니다.",
			);
			expect(
				loadSenders({
					...messages,
					messageCount: 61,
					senders: [
						{ kind: "agent", name: "청구 내보내기", count: 24 },
						{ kind: "person", count: 19 },
						{ kind: "agent", name: "ops", count: 18 },
					],
				}),
			).toBe("청구 내보내기 24개, 나 19개, 그 외 에이전트 18개");
			expect(loadSentence(fact)).toBe(
				"이 에이전트는 최근 3시간 동안 7번 압축했습니다.",
			);
			expect(loadSentence(messages)).toBe(
				"이 에이전트는 최근 3시간 동안 메시지 42개를 받았습니다. Dure가 일부 작업을 넘기도록 제안했습니다.",
			);
			expect(loadSenders(fact)).toBe(
				"roadmap-2662 18개, 나 11개, 그 외 에이전트 13개",
			);
		}
	},
);

it.each(LANGUAGES)(
	"labels the remaining senders in About in $id",
	async ({ id }) => {
		await ensureLangLoaded(id);
		setLang(id);
		const senders = fact.senders.slice(0, 5);
		const one = loadSenderRows({
			...fact,
			senders: senders.slice(0, 4),
			messageCount: 34,
		});
		const two = loadSenderRows({ ...fact, senders, messageCount: 36 });
		const unknown = loadSenderRows({ ...fact, senders, messageCount: 40 });
		for (const rows of [one, two, unknown]) {
			expect(rows).toHaveLength(rows === unknown ? 5 : 4);
			for (const { label } of rows)
				expect(label).not.toMatch(/agents\.compaction|team\.personal|[{}]/);
		}
		expect(one[3].count).toBe(2);
		expect(two[3].count).toBe(4);
		expect(unknown.slice(0, 4)).toEqual(two);
		expect(unknown[4].count).toBe(4);
		const names = [two[1].label, one[3].label, two[3].label, unknown[4].label];
		if (id === "en")
			expect(names).toEqual(["You", "1 other", "2 others", "No sender named"]);
		if (id === "ko")
			expect(names).toEqual(["나", "그 외 1개", "그 외 2개", "보낸 사람 표시 없음"]);
	},
);

it.each(LANGUAGES)(
	"starts no tooltip part with a comma in $id",
	async ({ id }) => {
		await ensureLangLoaded(id);
		setLang(id);
		for (const part of senderParts(fact) ?? [])
			expect(part.text).not.toMatch(/^[,、，]/);
	},
);

it("does not describe the person as another agent when two agents sent more", () => {
	expect(
		loadSenders({
			...fact,
			messageCount: 46,
			senders: [
				{ kind: "agent", name: "lead", count: 25 },
				{ kind: "agent", name: "engine", count: 19 },
				{ kind: "person", count: 2 },
			],
		}),
	).toBe(
		"In that time it got 46 messages: 25 from lead, 19 from engine and 2 from you.",
	);
});

it.each(LANGUAGES)(
	"says which messages name no sender in $id",
	async ({ id }) => {
		await ensureLangLoaded(id);
		setLang(id);
		const line = loadSenders({
			...fact,
			line: "messages",
			messageCount: 4,
			senders: [],
		});
		expect(line).toBeUndefined();
		expect(loadSenderRows({ ...fact, messageCount: 4, senders: [] })).toEqual([
			{ label: t("agents.compaction.noSenderLabel"), count: 4 },
		]);
		expect(loadSenders({ ...fact, messageCount: 42, senders: fact.senders.slice(0, 3) }))
			.not.toMatch(/agents\.compaction|[{}]/);
		if (id === "en")
			expect(
				loadSenders({
					...fact,
					line: "messages",
					messageCount: 12,
					senders: [
						{ kind: "agent", name: "editor", count: 5 },
						{ kind: "person", count: 3 },
						{ kind: "agent", name: "ops", count: 1 },
					],
				}),
			).toBe(
				"5 from editor, 3 from you, 1 from 1 other agent and 3 with no sender named.",
			);
	},
);
