import { describe, expect, it } from "vitest";
import { readCloudPushRequest, readCloudResult } from "@/lib/agents/chat/cloudResult";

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

describe("readCloudPushRequest", () => {
	it("reads what Dure asked for, and nothing from other evidence", () => {
		const branch = "codex/dure-1";
		const read = (value: unknown, kind = "cloud_push_request") =>
			readCloudPushRequest(evidence(value, "dure", kind))?.copy;
		expect(read({ branch, byDefault: true })).toBe("agents.chat.cloudPush.byDefault");
		expect(read({ branch, byDefault: false })).toBe("agents.chat.cloudPush.asTold");
		expect(read({ branch })).toBeUndefined();
		expect(read({ branch, byDefault: true }, "cloud_result")).toBeUndefined();
	});
});
