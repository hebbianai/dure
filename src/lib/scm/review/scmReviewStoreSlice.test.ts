import { describe, expect, it } from "vitest";
import { createScmReviewStoreSlice } from "./scmReviewStoreSlice";

/** Minimal host harness — applies updater patches the way zustand's set does. */
function harness() {
	const slice = createScmReviewStoreSlice((updater) => {
		host.state = { ...host.state, ...updater(host.state) };
	});
	const host = { state: slice };
	return host;
}

describe("scmReviewStoreSlice", () => {
	it("addDiffComment는 생성된 코멘트를 돌려주고 에이전트별로 쌓는다", () => {
		const host = harness();
		const created = host.state.addDiffComment({
			agentId: "a1",
			filePath: "src/a.ts",
			line: 3,
			body: "rename this",
			now: 1000,
		});
		expect(created.agentId).toBe("a1");
		expect(host.state.diffComments.a1).toEqual([created]);
	});

	it("코멘트 수정은 sent 표시를 지우고, 스냅샷 일치분만 sentAt를 받는다", () => {
		const host = harness();
		const c = host.state.addDiffComment({
			agentId: "a1",
			filePath: "src/a.ts",
			line: 0,
			body: "v1",
			now: 1000,
		});
		host.state.markDiffCommentsSent("a1", [{ id: c.id, body: "v1" }], 2000);
		expect(host.state.diffComments.a1[0].sentAt).toBe(2000);
		host.state.updateDiffComment("a1", c.id, "v2");
		expect(host.state.diffComments.a1[0].sentAt).toBeUndefined();
		// 전송 중 수정된 코멘트는 스냅샷과 달라 미전송으로 남는다.
		host.state.markDiffCommentsSent("a1", [{ id: c.id, body: "v1" }], 3000);
		expect(host.state.diffComments.a1[0].sentAt).toBeUndefined();
	});

	it("코멘트 목록이 없는 에이전트에 대한 수정·삭제·전송 표시는 아무것도 만들지 않는다", () => {
		const host = harness();
		host.state.updateDiffComment("ghost", "c1", "body");
		host.state.removeDiffComment("ghost", "c1");
		host.state.markDiffCommentsSent("ghost", [], 1000);
		expect(host.state.diffComments).toEqual({});
	});
});
