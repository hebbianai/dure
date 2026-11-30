import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { beforeEach, describe, expect, it } from "vitest";
import { setLang } from "@/lib/i18n";
import { gitReadErrorMessage, gitReadFailureOf } from "./gitReadFailure";

// reader.rs prints exactly these tokens and its tests read the same table, so
// a code added on one side without the other fails here or there.
const table = JSON.parse(
	readFileSync(
		fileURLToPath(
			new URL(
				"../../../../crates/dure-app/source-control/testdata/git-read-failures-v1.json",
				import.meta.url,
			),
		),
		"utf8",
	),
) as { schemaVersion: number; prefix: string; codes: string[] };

describe("git read failures", () => {
	beforeEach(() => setLang("en"));

	it("reads the shared table", () => {
		expect(table.schemaVersion).toBe(1);
		expect(table.codes.length).toBeGreaterThan(0);
	});

	it.each(table.codes)("translates the reader's own %s refusal", (code) => {
		const token = `${table.prefix}${code}`;

		expect(gitReadFailureOf(token)).toBe(code);
		const message = gitReadErrorMessage(token);
		expect(message).not.toContain("git_read:");
		expect(message).not.toMatch(/^scm\./);
	});

	it("finds the token behind context a backend caller added", () => {
		expect(
			gitReadFailureOf(
				"The review worktree is unavailable: git_read:timed_out",
			),
		).toBe("timed_out");
	});

	it("says the size limit plainly, never as an empty or cut diff", () => {
		expect(gitReadErrorMessage("git_read:output_too_large")).toBe(
			"These changes are too large to show here. Review them with git diff in a terminal.",
		);
	});

	it("keeps git's own words for git's own refusals", () => {
		const refusal =
			"fatal: not a git repository (or any of the parent directories): .git\n";

		expect(gitReadFailureOf(refusal)).toBeNull();
		expect(gitReadErrorMessage(refusal)).toBe(refusal);
		expect(gitReadErrorMessage(new Error("Could not find that commit"))).toBe(
			"Could not find that commit",
		);
	});

	it("does not treat an unknown code as one of its own", () => {
		expect(gitReadFailureOf("git_read:constructor")).toBeNull();
		expect(gitReadErrorMessage("git_read:something_new")).toBe(
			"git_read:something_new",
		);
	});
});
