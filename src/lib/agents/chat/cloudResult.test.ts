import { describe, expect, it } from "vitest";
import { readCloudResult } from "@/lib/agents/chat/cloudResult";

const evidence = (value: unknown, namespace = "dure", kind = "cloud_result") =>
	({ type: "provider_evidence", namespace, kind, value }) as const;

describe("readCloudResult", () => {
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
