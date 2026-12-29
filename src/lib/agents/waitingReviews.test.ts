// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { answerWaitingReview, installWaitingReviews, refreshWaitingReviews } from "@/lib/agents/waitingReviews";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";
import { waitingReview } from "@/test/waitingReviewFixture";

const request = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc/dureBackend", async (original) => ({
	...(await original<object>()),
	createDureBackendRequester: () => request,
}));

const waiting = "agent_runtime.pr_review.waiting.v1";
const answer = "agent_runtime.pr_review.person_answer.v1";
const { authority, canAnswer, ...question } = waitingReview;
const listed = (...questions: unknown[]) => ({ result: { schemaVersion: 1, canAnswer: true, questions }, routeAuthority: authority });
const reviews = () => useAgentAttention.getState().waitingReviews;
const refresh = async (...missingCapabilities: string[]) => {
	useBackendCompatibilityStore.setState({ profiles: [
		testDureBackendProfile("server", "ssh"),
		testDureBackendProfile("local", "local", { missingCapabilities }),
	] });
	await vi.advanceTimersByTimeAsync(0);
};

let stop: () => void;
beforeEach(() => {
	vi.useFakeTimers();
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
	useBackendCompatibilityStore.setState({ profiles: [] });
	request.mockReset().mockResolvedValue(listed(question));
	stop = installWaitingReviews();
});
afterEach(() => {
	stop();
	vi.useRealTimers();
});

it("shares one local read across authors and drops a superseded question on the next refresh", async () => {
	const other = { ...question, id: "13", authorId: "ash", files: undefined };
	request.mockResolvedValueOnce(listed(question, other)).mockResolvedValue(listed(other));
	await refresh();
	expect(request).toHaveBeenCalledExactlyOnceWith(waiting, { schemaVersion: 1 }, { kind: "complete_selected_snapshot" });
	expect(reviews()).toEqual([waitingReview, { ...other, authority, canAnswer }]);
	await refresh();
	expect(reviews().map((q) => q.id)).toEqual(["13"]);
	stop();
	await refresh();
	expect(request).toHaveBeenCalledTimes(2);
});

it("does not duplicate an unfinished read or bring back a review answered during it", async () => {
	await refresh();
	let finish!: (response: ReturnType<typeof listed>) => void;
	request.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
	await refresh();
	await refresh();
	expect(request).toHaveBeenCalledTimes(2);
	request.mockResolvedValueOnce({ result: { schemaVersion: 1, state: "yes" } });
	await answerWaitingReview(waitingReview);
	finish(listed(question));
	await vi.advanceTimersByTimeAsync(0);
	expect(reviews()).toEqual([]);
});

it("supersedes a read started before a reader change", async () => {
	await refresh();
	let finish!: (response: ReturnType<typeof listed>) => void;
	request.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; })).mockResolvedValue(listed());
	await refresh();
	refreshWaitingReviews();
	finish(listed(question));
	await vi.advanceTimersByTimeAsync(0);
	expect(request).toHaveBeenCalledTimes(3);
	expect(reviews()).toEqual([]);
});

it("does not ask an older backend, even with a current server", async () => {
	await refresh(waiting, answer);
	expect(request).not.toHaveBeenCalled();
	expect(reviews()).toEqual([]);
});

it("stops probing a backend whose transport reports the list capability missing", async () => {
	request.mockRejectedValue(new DureBackendRequestError("backend_transport_capability_missing", "old",
		{ kind: "transport" }, { capability: waiting }));
	await refresh();
	await refresh();
	expect(reviews()).toEqual([]);
	expect(request).toHaveBeenCalledTimes(1);
});

it.each([[[], true], [[answer], false]] as const)("offers an answer unless the backend lacks %j", async (missing, allowed) => {
	await refresh(...missing);
	expect(reviews()).toEqual([{ ...waitingReview, canAnswer: allowed }]);
});

it("keeps the facts without answers when the backend can't prove who answers", async () => {
	const list = listed(question);
	request.mockResolvedValue({ ...list, result: { ...list.result, canAnswer: false } });
	await refresh();
	expect(reviews()).toEqual([{ ...waitingReview, canAnswer: false }]);
});

it.each([undefined, null, 1, "true", {}])("requires an explicit boolean even with the capability, received %j", async (flag) => {
	request.mockResolvedValue({ routeAuthority: authority, result: {
		schemaVersion: 1, questions: [question], ...(flag === undefined ? {} : { canAnswer: flag }),
	} });
	await refresh();
	expect(reviews()).toEqual([{ ...waitingReview, canAnswer: false }]);
});

it("never offers a short commit, unsafe URL or incomplete file list", async () => {
	for (const patch of [{ head: "7ac412e" }, { url: "file:///pull/42" }, { files: ["db/new.sql", null] }]) {
		request.mockResolvedValueOnce(listed({ ...question, ...patch }));
		await refresh();
		expect(reviews()).toEqual([]);
	}
});

it("rejects malformed or unrelated replacements without evicting the listed question", async () => {
	await refresh();
	for (const patch of [{ head: "6ae32d9" }, { files: [null] }, { readerId: "someone" }, { url: "file:///pull/42" }]) {
		request.mockResolvedValueOnce({ result: { schemaVersion: 1, state: "moved", base: "main",
			question: { ...question, id: "13", ...patch } } });
		await expect(answerWaitingReview(waitingReview)).rejects.toThrow();
		expect(reviews()).toEqual([waitingReview]);
	}
});
