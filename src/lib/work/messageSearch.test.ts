import { describe, expect, it, vi } from "vitest";
import type { DirectSearched } from "@/lib/team/direct/directConversations";
import type { TeamMessage } from "@/lib/team/teamModel";
import { createMessageSearch, type MessageSearch } from "@/lib/work/messageSearch";

const found = (...said: [conversation: string, atMs: number][]): DirectSearched => ({
	hits: said.map(([conversation, createdAtMs]) => ({ conversation, createdAtMs, seq: createdAtMs }) as TeamMessage),
	more: false,
});
const source = (profile: string, at = "ready") => ({ source: { profile }, at });

function searching() {
	const asked: { profile: string; text: string; answer(answer: DirectSearched): Promise<void> }[] = [];
	const told = vi.fn<(found: MessageSearch) => void>();
	const search = createMessageSearch(
		(profile, text) =>
			new Promise((resolve) =>
				asked.push({
					profile,
					text,
					answer: async (answer) => {
						resolve(answer);
						await new Promise<void>((done) => setTimeout(done));
					},
				}),
			),
		told,
	);
	const shown = () => told.mock.lastCall?.[0];
	return { asked, told, search, shown, keys: () => shown()?.hits.map(({ key }) => key) };
}

describe("searching the messages of every computer (#3270)", () => {
	it("shows what each found as it answers, newest first, and which were not searched", async () => {
		const { asked, search, shown, keys } = searching();
		search.look("pool", [source("local"), source("build"), source("old"), source("away")]);
		expect(asked.map(({ profile, text }) => [profile, text])).toEqual([
			["local", "pool"],
			["build", "pool"],
			["old", "pool"],
			["away", "pool"],
		]);
		await asked[0].answer(found(["a", 1], ["b", 3]));
		expect(keys()).toEqual(["local b", "local a"]);
		expect(shown()).toMatchObject({ text: "pool", pending: true, missed: [] });
		await asked[1].answer({ ...(found(["a", 2]) as object), more: true, part: true } as DirectSearched);
		await asked[2].answer("old");
		await asked[3].answer("unreachable");
		expect(keys()).toEqual(["local b", "build a", "local a"]);
		expect(shown()).toMatchObject({
			pending: false,
			more: true,
			missed: [
				{ source: { profile: "build" }, why: "part" },
				{ source: { profile: "old" }, why: "old" },
				{ source: { profile: "away" }, why: "unreachable" },
			],
		});
	});

	it("shows something new on one computer while another is in a break, whose matches stay", async () => {
		const { asked, search, shown, keys } = searching();
		search.look("pool", [source("local"), source("build")]);
		await asked[0].answer(found(["a", 1]));
		await asked[1].answer(found(["b", 2]));
		search.look("pool", [source("local", "ready, new"), source("build", "waiting")]);
		await asked[3].answer("reading");
		await asked[2].answer(found(["a", 1], ["a", 3]));
		expect(keys()).toEqual(["local a", "build b", "local a"]);
		expect(shown()).toMatchObject({ pending: false, missed: [] });
	});

	it("lets a slow search answer though messages keep coming, then searches once more", async () => {
		const { asked, search, keys } = searching();
		search.look("pool", [source("local"), source("build", "1")]);
		await asked[0].answer(found());
		for (const at of ["2", "3", "4"]) search.look("pool", [source("local"), source("build", at)]);
		expect(asked).toHaveLength(2);
		await asked[1].answer(found(["b", 1]));
		expect(keys()).toEqual(["build b"]);
		expect(asked).toHaveLength(3);
		await asked[2].answer(found(["b", 1], ["b", 4]));
		expect(keys()).toEqual(["build b", "build b"]);
		expect(asked).toHaveLength(3);
	});

	it("searches again after a break that came and went during a search, and calls a server by its new name", async () => {
		const { asked, search, shown } = searching();
		const attic = (server: string, at: string) => ({ source: { profile: "attic", server }, at });
		search.look("pool", [attic("Attic", "ready")]);
		search.look("pool", [attic("Attic", "waiting")]);
		search.look("pool", [attic("Attic", "ready")]);
		await asked[0].answer("unreachable");
		expect(asked).toHaveLength(2);
		search.look("pool", [attic("Loft", "ready")]);
		expect(shown()?.missed).toEqual([{ source: { profile: "attic", server: "Loft" }, why: "unreachable" }]);
		await asked[1].answer(found(["a", 1]));
		expect(shown()).toMatchObject({ missed: [], pending: false });
		expect(asked).toHaveLength(2);
	});

	it("drops what a computer that left the list found, and every answer to other words or after a stop", async () => {
		const { asked, told, search, keys } = searching();
		search.look("pool", [source("local"), source("build")]);
		await asked[0].answer(found(["a", 1]));
		await asked[1].answer(found(["b", 2]));
		search.look("pool", [source("local")]);
		expect(keys()).toEqual(["local a"]);
		search.look("redirects", [source("local")]);
		search.look("redirect", [source("local")]);
		told.mockClear();
		await asked[2].answer(found(["c", 1]));
		expect(told).not.toHaveBeenCalled();
		search.stop();
		await asked[3].answer(found(["c", 1]));
		expect(told).not.toHaveBeenCalled();
	});
});
