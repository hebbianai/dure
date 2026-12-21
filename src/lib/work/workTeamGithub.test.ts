import { describe, expect, it, vi } from "vitest";
import {
	createWorkTeamGithubCache,
	parseClaimIssueNumber,
} from "@/lib/work/workTeamGithub";

describe("parseClaimIssueNumber", () => {
	it("parses plain, hash-prefixed, qualified, and URL issue references", () => {
		expect(parseClaimIssueNumber("2651")).toBe(2651);
		expect(parseClaimIssueNumber("#2651")).toBe(2651);
		expect(parseClaimIssueNumber("hebbianai/dure#2651")).toBe(2651);
		expect(
			parseClaimIssueNumber("https://github.com/hebbianai/dure/issues/2651"),
		).toBe(2651);
		expect(
			parseClaimIssueNumber(
				"https://github.com/hebbianai/dure/issues/2651#issuecomment-123",
			),
		).toBe(2651);
		expect(parseClaimIssueNumber("0")).toBeUndefined();
		expect(parseClaimIssueNumber("fix-login")).toBeUndefined();
		expect(parseClaimIssueNumber(undefined)).toBeUndefined();
	});
});

describe("createWorkTeamGithubCache", () => {
	it("caches issue and PR lookups within TTL and deduplicates in-flight calls", async () => {
		let clock = 1000;
		const fetchIssue = vi.fn().mockResolvedValue({
			number: 412,
			title: "Say what went wrong when sign-in fails",
			closed: false,
		});
		const fetchPullRequest = vi.fn().mockResolvedValue({
			number: 418,
			title: "fix: sign-in error",
			state: "open",
			headRefName: "agent/login-fix",
		});
		const cache = createWorkTeamGithubCache({
			fetchIssue,
			fetchPullRequest,
			now: () => clock,
			successTtlMs: 60_000,
			failureTtlMs: 30_000,
		});

		const [a, b] = await Promise.all([
			cache.ensureIssue("/repo", 412),
			cache.ensureIssue("/repo", 412),
		]);
		expect(a?.title).toBe("Say what went wrong when sign-in fails");
		expect(b).toEqual(a);
		expect(fetchIssue).toHaveBeenCalledTimes(1);
		expect(cache.peekIssue("/repo", 412)?.title).toBe(
			"Say what went wrong when sign-in fails",
		);

		// Within TTL, returns cached value without refetching.
		clock += 30_000;
		await cache.ensureIssue("/repo", 412);
		expect(fetchIssue).toHaveBeenCalledTimes(1);

		// Past TTL, refreshes.
		clock += 31_000;
		await cache.ensureIssue("/repo", 412);
		expect(fetchIssue).toHaveBeenCalledTimes(2);

		// PR caching works the same way.
		const pr = await cache.ensurePullRequest("/repo", "agent/login-fix");
		expect(pr?.number).toBe(418);
		await cache.ensurePullRequest("/repo", "agent/login-fix");
		expect(fetchPullRequest).toHaveBeenCalledTimes(1);
	});

	it("caches failed lookups briefly so gh is not hammered", async () => {
		let clock = 1000;
		const fetchIssue = vi.fn().mockRejectedValue(new Error("offline"));
		const cache = createWorkTeamGithubCache({
			fetchIssue,
			now: () => clock,
			failureTtlMs: 30_000,
		});

		expect(await cache.ensureIssue("/repo", 99)).toBeNull();
		expect(cache.peekIssue("/repo", 99)).toBeNull();
		clock += 10_000;
		expect(await cache.ensureIssue("/repo", 99)).toBeNull();
		expect(fetchIssue).toHaveBeenCalledTimes(1);

		clock += 25_000;
		expect(await cache.ensureIssue("/repo", 99)).toBeNull();
		expect(fetchIssue).toHaveBeenCalledTimes(2);
	});
});
