import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { beforeEach, describe, expect, it } from "vitest";
import { setLang } from "@/lib/i18n";
import {
	gitReadErrorMessage,
	gitReadFailureOf,
	gitReadFailureView,
} from "./gitReadFailure";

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
		expect(gitReadFailureView(token)).toEqual({ message, detail: null });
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

	it("names a folder that is not a repository in a sentence of its own", () => {
		expect(gitReadFailureView("git_read:not_versioned")).toEqual({
			message: "This folder isn't a Git repository.",
			detail: null,
		});
	});

	it("explains plainly when a review's worktree was replaced or its base commit is gone", () => {
		expect(gitReadFailureView("git_read:worktree_replaced")).toEqual({
			message:
				"Another repository now sits where this review's worktree was. Close this review, or start a new one on this repository.",
			detail: null,
		});
		expect(gitReadFailureView("git_read:base_commit_missing")).toEqual({
			message:
				"The commit this review compared against no longer exists. Close this review, or start a new one on this repository.",
			detail: null,
		});
	});

	it("leads with a sentence of its own and keeps git's words as the detail", () => {
		const refusal = "fatal: bad revision 'HEAD...origin/main'\n";

		expect(gitReadFailureOf(refusal)).toBeNull();
		expect(gitReadFailureView(refusal)).toEqual({
			message: "Git couldn't read these changes.",
			detail: "fatal: bad revision 'HEAD...origin/main'",
		});
	});

	it("keeps the backend's own sentence on a one-line answer", () => {
		expect(gitReadErrorMessage(new Error("Could not find that commit"))).toBe(
			"Could not find that commit",
		);
	});

	it.each([
		["ssh_exec_output_limit", "output_too_large"],
		["ssh_exec_timeout", "timed_out"],
	] as const)("reads the SSH route's %s ceiling as the reader's %s", (refusal, code) => {
		expect(gitReadFailureOf(refusal)).toBe(code);
		expect(gitReadFailureView(new Error(refusal))).toEqual({
			message: gitReadErrorMessage(`git_read:${code}`),
			detail: null,
		});
	});

	it("leaves the SSH route's other refusals in their own words", () => {
		expect(gitReadFailureOf("ssh_exec_stdin_closed")).toBeNull();
	});

	it("does not treat an unknown code as one of its own", () => {
		expect(gitReadFailureOf("git_read:constructor")).toBeNull();
		expect(gitReadErrorMessage("git_read:something_new")).toBe(
			"git_read:something_new",
		);
		expect(gitReadFailureView("git_read:something_new").detail).toBe(
			"git_read:something_new",
		);
	});
});
