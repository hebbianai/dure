import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { currentLang, setLang } from "@/lib/i18n";
import {
	readCloudChangesWaiting,
	readCloudPushRequest,
	readCloudResult,
} from "@/lib/agents/chat/cloudResult";

const evidence = (value: unknown, namespace = "dure", kind = "cloud_result") =>
	({ type: "provider_evidence", namespace, kind, value }) as const;

describe("readCloudResult", () => {
	const previous = currentLang();
	beforeAll(() => setLang("en"));
	afterAll(() => setLang(previous));
	it.each([
		["public", "Everyone can see"],
		["internal", "Everyone in the company can see"],
		["unknown", "Dure couldn't tell who can see this repository"],
	])("explains exposed commits with %s visibility", (repository, audience) => {
		const read = (commits: string[], count = commits.length) =>
			readCloudResult(evidence({
				branch: "codex/dure-1", state: "checked_out",
				addressWarning: { repository, commits, count },
			}))?.warning;
		const first = "a".repeat(40);
		const one = read([first]);
		expect(one).toContain("1 commit (aaaaaaaa)");
		expect(one).toContain(audience);
		expect(one).toContain("GitHub Support");
		expect(one).toContain("no-reply");
		expect(one).toContain("new name");
		expect(one).not.toContain(first);
		const many = read([first, "b".repeat(64)], 23);
		expect(many).toContain("23 commits (aaaaaaaa, bbbbbbbb");
		expect(many).toContain(audience);
		const ids = ["a", "b", "c", "d"].map((letter) => letter.repeat(40));
		expect(read(ids)).toContain("4 commits (aaaaaaaa, bbbbbbbb, cccccccc, …)");
		expect(read(ids.slice(0, 3))).toContain("3 commits (aaaaaaaa, bbbbbbbb, cccccccc)");
		expect(read(["person@example.org"])).toBeUndefined();
	});

	it("reads the branch and what became of it", () => {
		const branch = "codex/dure-1";
		expect(readCloudResult(evidence({ branch, commit: "a", state: "here" }))).toEqual({
			branch,
			here: true,
			copy: "agents.chat.cloudResult.here",
		});
		expect(readCloudResult(evidence({ branch, commit: "a", state: "own_commits" }))).toEqual({
			branch,
			here: false,
			copy: "agents.chat.cloudResult.ownCommits",
		});
	});

	it("leaves out other evidence and states it does not know", () => {
		const value = { branch: "codex/dure-1", commit: "a", state: "here" };
		expect(readCloudResult(evidence(value, "provider.codex"))).toBeUndefined();
		expect(readCloudResult(evidence(value, "dure", "turn_stop_asked"))).toBeUndefined();
		expect(readCloudResult(evidence({ ...value, state: "toString" }))).toBeUndefined();
		expect(readCloudResult(evidence({ ...value, branch: "" }))).toBeUndefined();
		expect(readCloudResult(evidence(null))).toBeUndefined();
	});
});

describe("readCloudPushRequest", () => {
	it("reads what Dure asked for, and nothing from other evidence", () => {
		const branch = "codex/dure-1";
		const read = (value: unknown, kind = "cloud_push_request") =>
			readCloudPushRequest(evidence(value, "dure", kind))?.copy;
		for (const repository of ["private", "internal", "public", "unknown"])
			expect(read({ branch, repository })).toBe(`agents.chat.cloudPush.${repository}`);
		expect(read({ branch, repository: "newer" })).toBe("agents.chat.cloudPush.unknown");
		expect(read({ branch, repository: "public", allowed: true })).toBe("agents.chat.cloudPush.allowed");
		expect(read({ repository: "private" })).toBeUndefined();
		expect(read({ branch, repository: "private" }, "cloud_result")).toBeUndefined();
	});
});

describe("readCloudChangesWaiting", () => {
	it("reads the question, and a repository to remember only where it is named", () => {
		const branch = "codex/dure-1";
		const read = (value: unknown, kind = "cloud_changes_waiting") =>
			readCloudChangesWaiting(evidence(value, "dure", kind));
		expect(read({ branch, repository: "public", name: "sample/repo" })).toEqual({
			branch,
			repository: "sample/repo",
			seenBy: "public",
			copy: "agents.chat.cloudQuestion.public",
		});
		expect(read({ branch, repository: "newer" })).toEqual({
			branch,
			seenBy: "unknown",
			copy: "agents.chat.cloudQuestion.unknown",
		});
		expect(read({ repository: "public" })).toBeUndefined();
		expect(read({ branch, repository: "public" }, "cloud_result")).toBeUndefined();
	});
});
