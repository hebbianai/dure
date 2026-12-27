import { afterEach, expect, it } from "vitest";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import { LANGUAGES } from "@/locales/languages";
import { loadSentence, loadSenders } from "./compaction";

const fact = {
	episode: "one",
	todayCount: 7,
	todaySeconds: 0,
	heldSeconds: 0,
	figureSeconds: 0,
	line: "often",
	showLine: false,
	compactionCount: 7,
	untilMs: 1,
	messageCount: 42,
	senders: [
		{ name: "roadmap-2662", count: 18 },
		{ count: 11 },
		...[3, 2, 2, 2, 2, 2].map((count, index) => ({
			name: `agent-${index}`,
			count,
		})),
	],
} as const;

afterEach(() => setLang("en"));

it.each(LANGUAGES)("fills the two lines in $id", async ({ id }) => {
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
	if (id === "ko") {
		expect(loadSentence(fact)).toBe(
			"최근 3시간 동안 7번 압축했습니다. 할 일이 너무 많을 수 있습니다.",
		);
		expect(loadSentence(messages)).toBe(
			"최근 3시간 동안 메시지 42개를 받았습니다. 할 일이 너무 많을 수 있어 Dure가 알렸습니다.",
		);
		expect(loadSenders(fact)).toBe(
			"그동안 메시지 42개를 받았습니다: roadmap-2662에게서 18개, 나에게서 11개, 다른 에이전트 6명에게서 13개.",
		);
	}
});

it("does not describe the person as another agent when two agents sent more", () => {
	expect(
		loadSenders({
			...fact,
			messageCount: 46,
			senders: [
				{ name: "lead", count: 25 },
				{ name: "engine", count: 19 },
				{ count: 2 },
			],
		}),
	).toBe(
		"In that time it got 46 messages: 25 from lead, 19 from engine and 2 from you.",
	);
});

it.each(LANGUAGES)(
	"groups unidentified deliveries without inventing a name in $id",
	async ({ id }) => {
		await ensureLangLoaded(id);
		setLang(id);
		for (const senders of [[], [{ name: "unregistered", count: 4 }]]) {
			const line = loadSenders({
				...fact,
				line: "messages",
				messageCount: 4,
				senders,
			});
			expect(line).toContain("4");
			expect(line).not.toMatch(/unregistered|agents\.compaction|[{}]/);
			if (id === "en") expect(line).toBe("4 from others.");
		}
		if (id === "en")
			expect(
				loadSenders({
					...fact,
					line: "messages",
					messageCount: 12,
					senders: [
						{ name: "editor", count: 5 },
						{ count: 3 },
						{ name: "ops", count: 1 },
					],
				}),
			).toBe("5 from editor, 3 from you and 4 from others.");
	},
);
