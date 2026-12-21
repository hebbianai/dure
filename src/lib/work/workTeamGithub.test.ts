import { describe, expect, it, vi } from "vitest";
import {
	createWorkTeamGithubCache,
	parseClaimIssueNumber,
	TEAM_GITHUB_REFRESH_MS,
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
	it("batches a repository's issue numbers into one call, caches for 5 minutes, and deduplicates in-flight reads", async () => {
		let clock = 1000;
		const fetchIssues = vi.fn().mockResolvedValue(
			new Map([
				[
					412,
					{
						number: 412,
						title: "Say what went wrong when sign-in fails",
						closed: false,
						url: "https://github.com/hebbianai/dure/issues/412",
					},
				],
				[
					418,
					{
						number: 418,
						title: "Start the app faster after signing in",
						closed: false,
					},
				],
			]),
		);
		const fetchPullRequest = vi.fn().mockResolvedValue({
			number: 418,
			title: "fix: sign-in error",
			state: "open",
			url: "https://github.com/hebbianai/dure/pull/418",
		});
		const cache = createWorkTeamGithubCache({
			fetchIssues,
			fetchPullRequest,
			now: () => clock,
		});

		await Promise.all([
			cache.ensureIssues("/repo", [412, 418, 412]),
			cache.ensureIssues("/repo", [418]),
		]);
		expect(fetchIssues).toHaveBeenCalledTimes(1);
		expect(fetchIssues).toHaveBeenCalledWith("/repo", [412, 418]);
		expect(cache.peekIssue("/repo", 412)?.title).toBe(
			"Say what went wrong when sign-in fails",
		);
		expect(cache.peekIssue("/repo", 418)?.title).toBe(
			"Start the app faster after signing in",
		);

		// Within 5-minute TTL, no extra calls are made.
		clock += TEAM_GITHUB_REFRESH_MS - 1_000;
		await cache.ensureIssues("/repo", [412, 418]);
		expect(fetchIssues).toHaveBeenCalledTimes(1);

		// Past 5-minute TTL, refreshes in one batched call.
		clock += 2_000;
		await cache.ensureIssues("/repo", [412, 418]);
		expect(fetchIssues).toHaveBeenCalledTimes(2);

		// PR caching uses the same 5-minute TTL.
		const pr = await cache.ensurePullRequest("/repo", "agent/login-fix");
		expect(pr?.number).toBe(418);
		await cache.ensurePullRequest("/repo", "agent/login-fix");
		expect(fetchPullRequest).toHaveBeenCalledTimes(1);
	});

	it("waits for the next 5-minute refresh after a failure without fast retries", async () => {
		let clock = 1000;
		const fetchIssues = vi.fn().mockRejectedValue(new Error("offline"));
		const fetchPullRequest = vi.fn().mockRejectedValue(new Error("offline"));
		const cache = createWorkTeamGithubCache({
			fetchIssues,
			fetchPullRequest,
			now: () => clock,
		});

		await cache.ensureIssues("/repo", [99]);
		expect(cache.peekIssue("/repo", 99)).toBeNull();
		expect(await cache.ensurePullRequest("/repo", "agent/x")).toBeNull();

		// Still inside the 5-minute window: neither issue nor PR retries.
		clock += 4 * 60_000;
		await cache.ensureIssues("/repo", [99]);
		await cache.ensurePullRequest("/repo", "agent/x");
		expect(fetchIssues).toHaveBeenCalledTimes(1);
		expect(fetchPullRequest).toHaveBeenCalledTimes(1);

		// Once 5 minutes pass, the next refresh tries again.
		clock += 61_000;
		await cache.ensureIssues("/repo", [99]);
		await cache.ensurePullRequest("/repo", "agent/x");
		expect(fetchIssues).toHaveBeenCalledTimes(2);
		expect(fetchPullRequest).toHaveBeenCalledTimes(2);
	});
});
