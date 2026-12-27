import { beforeEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import type { Project } from "@/types";
import {
	changeNewAgentChoices,
	type NewAgentChoices,
	type StartNewAgentRequest,
} from "./newAgentDraft";
import {
	agentsWorkingIn,
	chosenCheckout,
	newAgentFolder,
	separateStartedWorktreePath,
	startWorktree,
	usesIsolatedWorktree,
	validCheckouts,
	withCheckout,
	worktreeName,
} from "./newAgentCheckout";

const gitExec = vi.hoisted(() => vi.fn());
vi.mock("@/lib/scm/history/git", () => ({ gitExec }));

const cedar: Project = { id: "cedar", name: "cedar", path: "/work/cedar", kind: "local", isRepo: true };
const base = "a".repeat(40);
const request = (patch: Partial<StartNewAgentRequest> = {}): StartNewAgentRequest => ({
	requestId: "0123abcd-0000-4000-8000-000000000000",
	body: "Fix the login page, please",
	files: [],
	projectId: "cedar",
	hostId: null,
	provider: "codex",
	accountId: null,
	model: null,
	effort: null,
	permission: "inherit",
	name: null,
	reportsTo: null,
	...patch,
});
const choosing = (checkout: Parameters<typeof withCheckout>[1]) =>
	request(withCheckout(request(), checkout));

beforeEach(() => {
	gitExec.mockReset().mockResolvedValue({ code: 0, stdout: `${base}\n`, stderr: "" });
});

describe("where a new agent works", () => {
	it("leaves the usual new worktree to the backend", async () => {
		await expect(startWorktree(request(), cedar)).resolves.toBeUndefined();
		expect(gitExec).not.toHaveBeenCalled();
	});
	it("asks for the project's own checkout or the chosen worktree", async () => {
		await expect(startWorktree(choosing({ kind: "own" }), cedar)).resolves.toEqual({
			kind: "project_root",
		});
		await expect(
			startWorktree(
				choosing({ kind: "existing", path: "/work/cedar/.worktrees/a", branch: "agent/a" }),
				cedar,
			),
		).resolves.toEqual({ kind: "existing_checkout_path", path: "/work/cedar/.worktrees/a" });
	});
	it("starts a new worktree from the chosen branch's commit, on a branch of its own", async () => {
		const chosen = choosing({ kind: "new", baseBranch: "release/2" });
		await expect(startWorktree(chosen, cedar)).resolves.toEqual({
			kind: "dedicated",
			branch: "agent/fix-the-login-page-0123abcd",
			base_commit_sha: base,
		});
		expect(gitExec).toHaveBeenCalledExactlyOnceWith(cedar, [
			"rev-parse",
			"--verify",
			"refs/heads/release/2^{commit}",
		]);
		await expect(
			startWorktree({ ...chosen, body: "로그인 고쳐 줘" }, cedar),
		).resolves.toMatchObject({ branch: "agent/agent-0123abcd" });
	});
	it("names the branch that is gone, and passes on a server that can't be reached", async () => {
		const chosen = choosing({ kind: "new", baseBranch: "gone" });
		gitExec.mockResolvedValueOnce({ code: 128, stdout: "", stderr: "fatal" });
		await expect(startWorktree(chosen, cedar)).rejects.toThrow(
			t("work.new.baseUnreadable", { branch: "gone" }),
		);
		gitExec.mockRejectedValueOnce(new Error("No route to host"));
		await expect(startWorktree(chosen, cedar)).rejects.toThrow("No route to host");
	});
	it("sends a cloud start's own place whatever was chosen here", async () => {
		await expect(
			startWorktree({ ...choosing({ kind: "own" }), cloud: { kind: "cloud" } }, cedar),
		).resolves.toEqual({ kind: "cloud" });
	});
	it("keeps each project's and picked folder's choice", () => {
		let choices: NewAgentChoices = request();
		const choose = (patch: Partial<NewAgentChoices>) => {
			choices = { ...choices, ...patch };
		};
		choose(withCheckout(choices, { kind: "own" }));
		choose({ projectId: "grove" });
		expect(chosenCheckout(choices)).toEqual({ kind: "new" });
		choose(withCheckout(choices, { kind: "new", baseBranch: "dev" }));
		choose({ projectId: null, folderPath: "/picked" });
		expect(chosenCheckout(choices)).toEqual({ kind: "new" });
		choose(withCheckout(choices, { kind: "own" }));
		choose({ hostId: "lab" });
		expect(chosenCheckout(choices)).toEqual({ kind: "new" });
		choose({ projectId: "cedar", folderPath: undefined, hostId: null });
		expect(chosenCheckout(choices)).toEqual({ kind: "own" });
		choose({ projectId: "grove" });
		expect(chosenCheckout(choices)).toEqual({ kind: "new", baseBranch: "dev" });
	});
	it("takes a folder picked by hand as its own place, here or on a server", () => {
		const picked = { projectId: null, folderPath: "/srv/fern", hostId: null };
		expect(newAgentFolder({ ...picked, projectId: "cedar" }, [cedar])).toBe(cedar);
		expect(newAgentFolder(picked, [cedar])).toMatchObject({
			path: "/srv/fern", name: "fern", kind: "local", isRepo: false,
		});
		expect(newAgentFolder({ ...picked, hostId: "lab" }, [cedar])).toMatchObject({
			path: "/srv/fern", kind: "ssh", sshHostId: "lab", isRepo: false,
		});
		// Another folder is not what the last picker saw.
		const repo = changeNewAgentChoices(request({ projectId: null, hostId: "lab" }), {
			folderPath: "/srv/fern", folderIsRepo: true,
		});
		expect(newAgentFolder(repo, [cedar])?.isRepo).toBe(true);
		expect(newAgentFolder(changeNewAgentChoices(repo, { folderPath: "/srv/fern/docs" }), [])?.isRepo).toBe(false);
		expect(newAgentFolder({ projectId: null, hostId: null }, [cedar])).toBeUndefined();
	});
	it("names the agents of this computer that have not ended in a folder", () => {
		const row = (name: string, patch: object = {}) => ({
			name,
			agent: {
				profile: "local", session: "live" as const,
				app: { worktreePath: "/w/a/" }, ...patch,
			},
		});
		const rows = [
			row("one"),
			row("two", { session: "unreached" }),
			row("ended", { session: "ended" }),
			row("server", { profile: "lab" }),
			row("elsewhere", { app: { worktreePath: "/w/ab" } }),
			{ name: "a conversation", agent: undefined },
		];
		expect(agentsWorkingIn("/w/a", rows, "local").map(({ name }) => name)).toEqual(["one", "two"]);
	});
	it("calls a worktree on no branch by its folder", () => {
		expect(worktreeName({ path: "/w/a", branch: "agent/a" })).toBe("agent/a");
		expect(worktreeName({ path: "/w/bisect", branch: "(detached)" })).toBe("bisect");
	});
	it("reads back only checkouts it could have kept", () => {
		expect(validCheckouts(undefined)).toBe(true);
		expect(validCheckouts({
			a: { kind: "own" },
			b: { kind: "new", baseBranch: "dev" },
			c: { kind: "existing", path: "/w", branch: "" },
		})).toBe(true);
		for (const bad of [null, [], { a: null }, { a: { kind: "new", baseBranch: "" } }, { a: { kind: "existing", path: 1 } }])
			expect(validCheckouts(bad)).toBe(false);
	});
	it("detects when a Git repository launch uses a fresh isolated worktree", () => {
		expect(usesIsolatedWorktree(true, { kind: "new" }, false)).toBe(true);
		expect(usesIsolatedWorktree(true, { kind: "new", baseBranch: "dev" }, false)).toBe(true);
		expect(usesIsolatedWorktree(false, { kind: "new" }, false)).toBe(false);
		expect(usesIsolatedWorktree(true, { kind: "own" }, false)).toBe(false);
		expect(
			usesIsolatedWorktree(true, { kind: "existing", path: "/w/a", branch: "a" }, false),
		).toBe(false);
		expect(usesIsolatedWorktree(true, { kind: "new" }, true)).toBe(false);
	});
	it("returns a separate worktree path only when distinct from launch place and not cloud", () => {
		expect(
			separateStartedWorktreePath({
				place: "/work/cedar",
				worktreePath: "/work/cedar/.worktrees/agent-1",
			}),
		).toBe("/work/cedar/.worktrees/agent-1");
		expect(
			separateStartedWorktreePath({
				place: "/work/cedar/",
				agentWorktreePath: "/work/cedar/.worktrees/agent-2",
			}),
		).toBe("/work/cedar/.worktrees/agent-2");
		expect(
			separateStartedWorktreePath({
				place: "/work/cedar",
				agentWorktreePath: "/work/cedar/",
			}),
		).toBeUndefined();
		expect(
			separateStartedWorktreePath({
				place: "Claude Cloud",
				agentWorktreePath: "/work/cedar",
				cloud: true,
			}),
		).toBeUndefined();
	});
});
