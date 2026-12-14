import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
	addCommand,
	catalogIds,
	DESKTOP_CATALOGS,
	englishFileFor,
	englishFiles,
	inCatalogFile,
	PHONE_CATALOGS,
	pendingText,
	placeFor,
	readEnglishIds,
	readPending,
	removeCommand,
	stalePending,
	translationFile,
	untranslated,
	withEntry,
	withoutEntry,
} from "./catalogFiles";

const FRAGMENT = `import other from "./other.json";

export const agents: Record<string, string> = {
\t...other,
\t"agents.chat.send": "Send",
\t"agents.chat.longHelp":
\t\t"A value on its own line.",
\t"agents.list.empty": "No agents"
};
`;

const scratchRepos: string[] = [];
afterEach(() => {
	for (const repo of scratchRepos.splice(0)) rmSync(repo, { recursive: true, force: true });
});

function scratchRepo(files: Record<string, string>): string {
	const repo = mkdtempSync(join(tmpdir(), "catalog-files-"));
	scratchRepos.push(repo);
	for (const [path, text] of Object.entries(files)) {
		mkdirSync(join(repo, path, ".."), { recursive: true });
		writeFileSync(join(repo, path), text);
	}
	return repo;
}

describe("catalog sets", () => {
	it("desktop translations mirror each English fragment, phone ones the one file", () => {
		expect(DESKTOP_CATALOGS.languages).toEqual(["zh", "ko", "ja", "es", "fr", "pt"]);
		expect(translationFile(DESKTOP_CATALOGS, "src/locales/en/agents.ts", "zh")).toBe(
			"src/locales/zh/agents.ts",
		);
		expect(translationFile(PHONE_CATALOGS, "mobile/src/locales/en.ts", "ko")).toBe(
			"mobile/src/locales/ko.ts",
		);
	});

	it("spells the commands a gate prints for each app", () => {
		expect(addCommand(DESKTOP_CATALOGS, "agents.chat.send")).toBe(
			'pnpm i18n:add agents.chat.send "<English text>"',
		);
		expect(addCommand(PHONE_CATALOGS)).toBe('pnpm i18n:add --phone <id> "<English text>"');
		expect(removeCommand(PHONE_CATALOGS, "chat.copyCode")).toBe(
			"pnpm i18n:remove --phone chat.copyCode",
		);
	});

	it("lists the English fragments, or the one English file", () => {
		const repo = scratchRepo({
			"src/locales/en/b.ts": "",
			"src/locales/en/a.ts": "",
			"src/locales/en/notes.json": "",
			"mobile/src/locales/en.ts": "",
		});
		expect(englishFiles(repo, DESKTOP_CATALOGS)).toEqual([
			"src/locales/en/a.ts",
			"src/locales/en/b.ts",
		]);
		expect(englishFiles(repo, PHONE_CATALOGS)).toEqual(["mobile/src/locales/en.ts"]);
	});
});

describe("catalog entries", () => {
	it("reads the IDs a file writes out, not the ones it spreads in", () => {
		expect(catalogIds(FRAGMENT)).toEqual([
			"agents.chat.send",
			"agents.chat.longHelp",
			"agents.list.empty",
		]);
	});

	it("refuses an entry that shares its line with other code, naming the file", () => {
		expect(() =>
			inCatalogFile("src/locales/fr/x.ts", () =>
				catalogIds('export const x = {\n\t"a.b": "1", "a.c": "2",\n};\n'),
			),
		).toThrow("src/locales/fr/x.ts: a.b shares its line with other code");
	});

	it("keeps a comment after an entry with that entry", () => {
		const commented = 'export const x = {\n\t"a.b": "1", // why\n\t"a.c": "2", /* note */\n};\n';
		expect(catalogIds(commented)).toEqual(["a.b", "a.c"]);
		expect(withoutEntry(commented, "a.b")).toBe('export const x = {\n\t"a.c": "2", /* note */\n};\n');
	});

	it("counts the IDs an English file spreads in from JSON as its own", () => {
		const repo = scratchRepo({
			"src/locales/en/app.ts": FRAGMENT.replace("./other.json", "../../quit.en.json"),
			"src/quit.en.json": '{ "app.quit.title": "Quit?" }',
		});
		expect(readEnglishIds(repo, DESKTOP_CATALOGS)).toEqual(
			new Map([
				[
					"src/locales/en/app.ts",
					["agents.chat.send", "agents.chat.longHelp", "agents.list.empty", "app.quit.title"],
				],
			]),
		);
	});

	it("adds an entry after its neighbour, in the file's indentation", () => {
		expect(withEntry(FRAGMENT, "agents.chat.stop", 'Stop "now"\n', "agents.chat.longHelp")).toBe(
			FRAGMENT.replace(
				'\t\t"A value on its own line.",\n',
				'\t\t"A value on its own line.",\n\t"agents.chat.stop": "Stop \\"now\\"\\n",\n',
			),
		);
	});

	it("adds a comma to a last entry that has none", () => {
		const added = withEntry(FRAGMENT, "agents.list.title", "Agents");
		expect(added).toContain(
			'\t"agents.list.empty": "No agents",\n\t"agents.list.title": "Agents",\n};',
		);
		expect(catalogIds(added).pop()).toBe("agents.list.title");
	});

	it("removes an entry and every line it fills", () => {
		expect(withoutEntry(FRAGMENT, "agents.chat.longHelp")).toBe(
			FRAGMENT.replace('\t"agents.chat.longHelp":\n\t\t"A value on its own line.",\n', ""),
		);
		expect(withoutEntry(FRAGMENT, "agents.list.empty")).toBe(
			FRAGMENT.replace('\t"agents.list.empty": "No agents"\n', ""),
		);
		expect(withoutEntry(FRAGMENT, "agents.chat.missing")).toBe(FRAGMENT);
	});
});

describe("where an ID belongs", () => {
	const files = new Map([
		["src/locales/en/agents.ts", ["agents.chat.send", "agents.chat.stop", "agents.list.empty"]],
		["src/locales/en/settings.ts", ["agents.settings.title", "settings.title"]],
	]);

	it("goes after the last entry sharing the most leading segments", () => {
		expect(placeFor("agents.chat.retry", files)).toEqual({
			file: "src/locales/en/agents.ts",
			after: "agents.chat.stop",
		});
		expect(placeFor("agents.settings.reset", files)).toEqual({
			file: "src/locales/en/settings.ts",
			after: "agents.settings.title",
		});
	});

	it("goes to the file holding most of its namespace on a tie", () => {
		expect(placeFor("agents.queue.title", files)).toEqual({
			file: "src/locales/en/agents.ts",
			after: "agents.list.empty",
		});
	});

	it("has no place when no file shares its first segment", () => {
		expect(placeFor("team.title", files)).toBeUndefined();
	});

	it("names the file that holds an existing ID", () => {
		expect(englishFileFor("agents.settings.title", files)).toBe("src/locales/en/settings.ts");
		expect(englishFileFor("settings.reset", files)).toBe("src/locales/en/settings.ts");
	});
});

describe("pending translations", () => {
	const english = { "agents.send": "Send", "agents.stop": "Stop", 에이전트: "Agent" };

	it("excuses a missing translation only while the ID is pending", () => {
		expect(untranslated(english, { "agents.send": "보내기" }, [])).toEqual(["agents.stop"]);
		expect(untranslated(english, { "agents.send": "보내기" }, ["agents.stop"])).toEqual([]);
	});

	it("names entries that should go", () => {
		expect(
			stalePending(
				["agents.send", "agents.gone", "agents.stop", "agents.stop", "에이전트"],
				english,
				[{ "agents.send": "보내기" }, { "agents.send": "发送" }],
			),
		).toEqual([
			"agents.send: every language has it",
			"agents.gone: no English entry",
			"agents.stop: listed twice",
			"에이전트: not a semantic ID",
		]);
	});

	it("writes each ID once, sorted", () => {
		expect(pendingText(["b.x", "a.y", "b.x"])).toBe('[\n  "a.y",\n  "b.x"\n]\n');
		expect(pendingText([])).toBe("[]\n");
	});

	it("reads a list of IDs, or none when the file is missing", () => {
		const repo = scratchRepo({ "src/locales/pending-translations.json": '["a.b"]' });
		expect(readPending(repo, DESKTOP_CATALOGS)).toEqual(["a.b"]);
		expect(readPending(repo, PHONE_CATALOGS)).toEqual([]);
		writeFileSync(join(repo, "src/locales/pending-translations.json"), '{"a.b": true}');
		expect(() => readPending(repo, DESKTOP_CATALOGS)).toThrow(/JSON array of IDs/);
	});
});
