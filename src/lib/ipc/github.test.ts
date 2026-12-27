import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ghExec, ghIssueSummaries } from "./github";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const invokeMock = vi.mocked(invoke);

/** Rust `ghx::GhExecOut` arrives in serde snake_case. */
const raw = (over: Partial<Record<string, unknown>> = {}) => ({
	stdout: "",
	stderr: "",
	code: 0,
	timed_out: false,
	missing: false,
	...over,
});

const lastArgs = (): string[] => {
	const calls = invokeMock.mock.calls;
	const last = calls[calls.length - 1];
	return (last?.[1] as { args?: string[] } | undefined)?.args ?? [];
};

beforeEach(() => {
	invokeMock.mockReset();
});

describe("ghExec", () => {
	it("maps snake_case response fields to camelCase", async () => {
		invokeMock.mockResolvedValue(
			raw({ stdout: "out", code: 1, timed_out: true }),
		);
		await expect(ghExec(["auth", "status"])).resolves.toEqual({
			stdout: "out",
			stderr: "",
			code: 1,
			timedOut: true,
			missing: false,
		});
	});

	it("passes null when repo and timeoutMs are omitted", async () => {
		invokeMock.mockResolvedValue(raw());
		await ghExec(["auth", "status"]);
		expect(invokeMock).toHaveBeenCalledWith("gh_exec", {
			repo: null,
			args: ["auth", "status"],
			timeoutMs: null,
		});
	});
});

describe("ghIssueSummaries", () => {
	it("fetches a repository's claimed issue numbers in one GraphQL call and tolerates partial NOT_FOUND", async () => {
		invokeMock.mockResolvedValueOnce(
			raw({
				code: 1,
				stdout: JSON.stringify({
					data: {
						repository: {
							i412: {
								number: 412,
								title: "Say what went wrong when sign-in fails",
								state: "OPEN",
								url: "https://github.com/hebbianai/dure/issues/412",
							},
							i999: null,
						},
					},
					errors: [{ type: "NOT_FOUND" }],
				}),
			}),
		);
		const result = await ghIssueSummaries("/work/dure", [999, 412, 412]);
		expect(invokeMock).toHaveBeenCalledTimes(1);
		expect(lastArgs()).toEqual([
			"api",
			"graphql",
			"-F",
			"owner=:owner",
			"-F",
			"repo=:repo",
			"-f",
			"query=query($owner:String!,$repo:String!){repository(owner:$owner,name:$repo){i412:issue(number:412){number title state url} i999:issue(number:999){number title state url}}}",
		]);
		expect(result?.get(412)).toEqual({
			number: 412,
			title: "Say what went wrong when sign-in fails",
			closed: false,
			url: "https://github.com/hebbianai/dure/issues/412",
		});
		expect(result?.has(999)).toBe(false);
	});

	it("returns null when gh is missing or the repository cannot be resolved", async () => {
		invokeMock.mockResolvedValueOnce(raw({ missing: true }));
		expect(await ghIssueSummaries("/work/dure", [412])).toBeNull();

		invokeMock.mockResolvedValueOnce(
			raw({ code: 1, stdout: JSON.stringify({ data: { repository: null } }) }),
		);
		expect(await ghIssueSummaries("/work/dure", [412])).toBeNull();
	});
});
