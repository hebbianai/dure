import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

/** Every source file under `folder` whose text matches `pattern`. */
function naming(folder: string, pattern: RegExp): string[] {
	return readdirSync(folder, { recursive: true, encoding: "utf8" })
		.map((file) => join(folder, file).replaceAll("\\", "/"))
		.filter((file) => /\.(ts|tsx|mjs|json|rs)$/u.test(file) && !/\.test\./u.test(file))
		.filter((file) => pattern.test(readFileSync(file, "utf8")))
		.sort();
}

describe("who can trust a folder", () => {
	// A pane action, a Hub message or a CLI command that reached one of these
	// would let an agent answer for the person.
	it("is only the person, on the main window's card", () => {
		expect(naming("src", /\bgiveFolderTrust\b/u)).toEqual([
			"src/lib/agents/folderQuestions.ts",
			"src/lib/ipc/dureFolderQuestions.ts",
		]);
		expect(naming("src", /\banswerFolderQuestion\b/u)).toEqual([
			"src/components/agents/FolderQuestionCard.tsx",
			"src/lib/agents/folderQuestions.ts",
		]);
		expect(naming("src", /<FolderQuestionCorner\b/u)).toEqual(["src/components/Toaster.tsx"]);
		expect(naming("src", /"folder_trust_give"/u)).toEqual(["src/lib/ipc/dureFolderQuestions.ts"]);
	});

	it("is no CLI command and no operation of a backend", () => {
		expect(naming("cli", /folder_trust_(?:give|take_back)|grant_folder_trust/u)).toEqual([]);
		expect(naming("crates/dure-app/control-plane/src", /grant_folder_trust|take_back_folder_trust/u)).toEqual([]);
	});
});
