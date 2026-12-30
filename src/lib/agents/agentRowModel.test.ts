import { describe, expect, it } from "vitest";
import {
	agentRowManagedState,
	agentRowModel,
	agentRowStatus,
} from "@/lib/agents/agentRowModel";

describe("agentRowModel", () => {
	it("says since when an agent rests, with the mark of an idle one, until a session of it runs", () => {
		const resting = { agentId: "a", title: "t", restingSinceMs: 5 };
		expect(agentRowModel({ ...resting, state: "exited" })).toMatchObject({ restingSinceMs: 5, dot: { state: "waiting" } });
		expect(agentRowModel({ ...resting, state: "working" })).not.toHaveProperty("restingSinceMs");
		// One whose last turn failed keeps that mark, and says that it rests
		// where nothing else says why it is listed.
		for (const state of ["exited", "unknown"] as const) {
			expect(agentRowModel({ ...resting, state, restsAfterFailure: true })).toMatchObject({
				restingSinceMs: 5,
				dot: { state: "error" },
			});
		}
	});

	it("keeps only the facts it has: every agent still gets a row", () => {
		expect(agentRowModel({ agentId: "a", title: "Fix the build" })).toEqual({
			agentId: "a",
			title: "Fix the build",
			dot: { state: undefined, unread: false },
			context: [],
		});
	});

	it("orders where the agent is: project, branch, then Space", () => {
		expect(
			agentRowModel({
				agentId: "a",
				title: "t",
				spaceName: "Review",
				projectName: "repo",
			}).context,
		).toEqual(["repo", "Review"]);
		expect(
			agentRowModel({
				agentId: "a",
				title: "t",
				spaceName: "Review",
				branch: "fix/build",
				projectName: "repo",
			}).context,
		).toEqual(["repo", "fix/build", "Review"]);
		expect(
			agentRowModel({ agentId: "a", title: "t", spaceName: "Review" }).context,
		).toEqual(["Review"]);
	});

	it("does not repeat the project its heading or manager already names", () => {
		const row = (projectNamedAbove?: string) =>
			agentRowModel({
				agentId: "a",
				title: "t",
				projectName: "dure",
				branch: "fix/build",
				...(projectNamedAbove ? { projectNamedAbove } : {}),
			}).context;
		// Under a heading or a manager in the same project: only the rest.
		expect(row("dure")).toEqual(["fix/build"]);
		// A worker in another project says its own.
		expect(row("site")).toEqual(["dure", "fix/build"]);
		// A flat list names it on every row.
		expect(row()).toEqual(["dure", "fix/build"]);
	});

	it("shows a path and a managed summary only when a relation says so", () => {
		const row = agentRowModel({
			agentId: "a",
			title: "t",
			path: ["coordinator", "worker"],
			managed: { count: 4, needsPerson: 1, working: 2 },
		});
		expect(row.path).toEqual(["coordinator", "worker"]);
		expect(row.managed).toEqual({ count: 4, needsPerson: 1, working: 2 });
		const bare = agentRowModel({
			agentId: "a",
			title: "t",
			path: [],
			managed: { count: 0, needsPerson: 0, working: 0 },
		});
		expect("path" in bare).toBe(false);
		expect("managed" in bare).toBe(false);
	});

	it("marks a result unread on its dot", () => {
		const row = agentRowModel({
			agentId: "a",
			title: "t",
			state: "waiting",
			hasResult: true,
			sinceMs: 7,
		});
		expect(row.status).toEqual({ kind: "result" });
		expect(row.dot).toEqual({ state: "waiting", unread: true });
		expect(row.sinceMs).toBe(7);
	});

	it("keeps a looked-at result listed without the unread ring", () => {
		const row = agentRowModel({
			agentId: "a",
			title: "t",
			state: "waiting",
			hasResult: true,
			unread: false,
		});
		expect(row.status).toEqual({ kind: "result" });
		expect(row.dot).toEqual({ state: "waiting", unread: false });
	});

	it("says when an agent continues by itself, while nothing else lists it", () => {
		// A failed turn its backend continues after the limit resets keeps
		// its error dot and says when.
		const waiting = agentRowModel({
			agentId: "a",
			title: "t",
			state: "error",
			continuesAtMs: 9_000,
		});
		expect(waiting.continuesAtMs).toBe(9_000);
		expect(waiting.status).toBeUndefined();
		expect(waiting.dot).toEqual({ state: "waiting", unread: false });
		// A person answered before the reset: the agent works again.
		expect(
			agentRowModel({ agentId: "a", title: "t", state: "working", continuesAtMs: 9_000 }),
		).not.toHaveProperty("continuesAtMs");
		// A question the person must answer is still the row's reason.
		const asked = agentRowModel({
			agentId: "a",
			title: "t",
			state: "input",
			needsPerson: { reason: "input" },
			continuesAtMs: 9_000,
		});
		expect(asked.status).toEqual({ kind: "input" });
		expect(asked).not.toHaveProperty("continuesAtMs");
	});

	it("says why recovery keeps a waiting agent on its own account", () => {
		const held = agentRowModel({
			agentId: "a",
			title: "t",
			state: "error",
			continuesAtMs: 9_000,
			heldReason: "other_organization",
			heldAccount: "Work",
		});
		expect(held).toMatchObject({
			continuesAtMs: 9_000,
			heldReason: "other_organization",
			heldAccount: "Work",
		});
		// The reason belongs to the wait: without one, the row says neither.
		const working = agentRowModel({
			agentId: "a",
			title: "t",
			state: "working",
			continuesAtMs: 9_000,
			heldReason: "pinned",
		});
		expect(working).not.toHaveProperty("heldReason");
	});

	it("says when a limit nothing continues resets, on the error it is listed for", () => {
		// Recovery is off: the agent still needs its person, and its row
		// says why it stopped and when its group runs again.
		const stopped = agentRowModel({
			agentId: "a",
			title: "t",
			state: "error",
			needsPerson: { reason: "error" },
			limitResetsAtMs: 9_000,
		});
		expect(stopped.status).toEqual({ kind: "error" });
		expect(stopped.limitResetsAtMs).toBe(9_000);
		// Only while it shows the error: a person resumed it.
		expect(
			agentRowModel({ agentId: "a", title: "t", state: "working", limitResetsAtMs: 9_000 }),
		).not.toHaveProperty("limitResetsAtMs");
	});
});

describe("agentRowManagedState", () => {
	it("leads with someone who needs a person, then someone working", () => {
		expect(
			agentRowManagedState({ count: 5, needsPerson: 1, working: 3 }),
		).toBe("blocked");
		expect(
			agentRowManagedState({ count: 5, needsPerson: 0, working: 3 }),
		).toBe("working");
		expect(
			agentRowManagedState({ count: 5, needsPerson: 0, working: 0 }),
		).toBeUndefined();
	});
});

describe("agentRowStatus", () => {
	it("names why the row is listed, needs-person first", () => {
		expect(agentRowStatus({ reason: "approval" }, true)).toEqual({
			kind: "approval",
		});
		expect(agentRowStatus({ reason: "input" }, false)).toEqual({
			kind: "input",
		});
		expect(agentRowStatus({ reason: "error" }, undefined)).toEqual({
			kind: "error",
		});
		expect(agentRowStatus({ reason: "unexpected_exit" }, undefined)).toEqual({
			kind: "unexpected_exit",
		});
		expect(
			agentRowStatus({ reason: "unexpected_exit", signIn: true }, undefined),
		).toEqual({ kind: "sign_in_exit" });
		expect(agentRowStatus(undefined, true)).toEqual({ kind: "result" });
		expect(agentRowStatus(undefined, false)).toBeUndefined();
		// Messages unsent text holds are their own reason, with their count.
		expect(
			agentRowStatus({ reason: "input" }, false, {
				reason: "held_prompts",
				count: 6,
			}),
		).toEqual({ kind: "held_prompts", count: 6 });
		expect(
			agentRowStatus({ reason: "input" }, false, { reason: "terminal_dialog" }),
		).toEqual({ kind: "input" });
	});
});

describe("the activity line", () => {
	const base = { agentId: "a", title: "t", prompt: "Fix\n  the  build" };

	it("is what the agent was asked, on one line", () => {
		expect(agentRowModel(base).activity).toEqual({
			kind: "asked",
			text: "Fix the build",
		});
		expect("activity" in agentRowModel({ ...base, prompt: "  " })).toBe(false);
	});

	it("is what the agent was asked as its words, without Markdown's marks", () => {
		expect(
			agentRowModel({
				...base,
				prompt: "## Next\n- Take **work-313** and run `pnpm test`",
			}).activity,
		).toEqual({
			kind: "asked",
			text: "Next Take work-313 and run pnpm test",
		});
		// Nothing but marks says nothing.
		expect("activity" in agentRowModel({ ...base, prompt: "```\n---" })).toBe(
			false,
		);
	});

	it("is the pending question's first question and how many more it asks", () => {
		const asking = { ...base, needsPerson: { reason: "input" as const } };
		expect(
			agentRowModel({ ...asking, questions: ["Which\n database?"] }).activity,
		).toEqual({ kind: "question", question: "Which database?", more: 0 });
		expect(
			agentRowModel({ ...asking, questions: ["Which database?", "Which checks?"] })
				.activity,
		).toEqual({ kind: "question", question: "Which database?", more: 1 });
		// Not on a row listed for anything else, nor once it is answered.
		for (const facts of [
			{ ...base, questions: ["Which database?"] },
			{ ...asking, questions: [] },
		]) {
			expect(agentRowModel(facts).activity).toEqual({
				kind: "asked",
				text: "Fix the build",
			});
		}
	});

	it("is the pending approval the Host projected, while one is pending", () => {
		expect(
			agentRowModel({
				...base,
				needsPerson: { reason: "approval" },
				approval: { toolName: "Bash", summary: "rm -rf build" },
			}).activity,
		).toEqual({ kind: "approval", toolName: "Bash", summary: "rm -rf build" });
		// An approval the provider did not describe falls back to the prompt.
		expect(
			agentRowModel({ ...base, needsPerson: { reason: "approval" } }).activity,
		).toEqual({ kind: "asked", text: "Fix the build" });
	});

	it("repeats a program's report only on a row the authority put there", () => {
		const programNotice = {
			kind: "question" as const,
			app: "Claude Code",
			message: "Which branch?",
		};
		const input = { ...base, needsPerson: { reason: "input" as const } };
		expect(agentRowModel({ ...input, programNotice }).activity).toEqual({
			kind: "terminal_wait",
			reason: "question",
			app: "Claude Code",
			message: "Which branch?",
		});
		expect(
			agentRowModel({ ...base, hasResult: true, programNotice }).activity,
		).toEqual({ kind: "asked", text: "Fix the build" });
	});

	it("names what a program waits on, without its status labels or the last prompt", () => {
		const input = { ...base, needsPerson: { reason: "input" as const } };
		// A label for the state is not repeated; the wait itself says it.
		expect(
			agentRowModel({
				...input,
				programNotice: { kind: "blocked", app: "Claude Code", message: "dialog open" },
			}).activity,
		).toEqual({ kind: "terminal_wait", reason: "dialog", app: "Claude Code" });
		for (const [kind, reason] of [
			["permission", "permission"],
			["question", "question"],
			["auth", "auth"],
		] as const) {
			expect(
				agentRowModel({ ...input, programNotice: { kind } }).activity,
			).toEqual({ kind: "terminal_wait", reason });
		}
		// The Host's own dialog wait reads as one even without a report.
		expect(
			agentRowModel({ ...input, hostWait: { reason: "terminal_dialog" } }).activity,
		).toEqual({ kind: "terminal_wait", reason: "dialog" });
		expect(
			agentRowModel({ ...input, hostWait: { reason: "resume_choice", attentionId: "a1" } }).activity,
		).toEqual({ kind: "terminal_wait", reason: "dialog" });
		// Claude's one-time question names itself, over an older report.
		expect(
			agentRowModel({
				...input,
				hostWait: { reason: "first_run_prompt" },
				programNotice: { kind: "question", app: "Claude Code" },
			}).activity,
		).toEqual({ kind: "terminal_wait", reason: "code_mode" });
		// So does an agent that has reported nothing since it started.
		expect(
			agentRowModel({
				...input,
				hostWait: { reason: "start_held" },
				programNotice: { kind: "question", app: "Claude Code" },
			}).activity,
		).toEqual({ kind: "terminal_wait", reason: "start" });
		// A provider that is signed out waits in its terminal too.
		const signedOut = { ...base, needsPerson: { reason: "sign_in" as const } };
		expect(agentRowModel({ ...signedOut, providerName: "Claude" }).activity).toEqual({
			kind: "terminal_wait",
			reason: "auth",
			app: "Claude",
		});
		expect(agentRowModel(signedOut).activity).toEqual({
			kind: "terminal_wait",
			reason: "auth",
		});
		// A failure keeps the program's words, attributed.
		expect(
			agentRowModel({
				...base,
				needsPerson: { reason: "error" },
				programNotice: { kind: "error", app: "Claude Code", message: "build failed" },
			}).activity,
		).toEqual({ kind: "program_failure", app: "Claude Code", message: "build failed" });
	});

	it("lists held messages as their own status, with their count and no second line", () => {
		const hostWait = { reason: "held_prompts", count: 6 } as const;
		const held = agentRowModel({
			...base,
			needsPerson: { reason: "input" },
			hostWait,
		});
		// The agent asks nothing: the row does not say it waits for input.
		expect(held.status).toEqual({ kind: "held_prompts", count: 6 });
		expect(held.activity).toBeUndefined();
		// Only an input wait reads this way; an approval keeps its own status.
		expect(
			agentRowModel({ ...base, needsPerson: { reason: "approval" }, hostWait })
				.status,
		).toEqual({ kind: "approval" });
		// Once the wait ends, a row without it says what was asked again.
		expect(agentRowModel({ ...base, hostWait })).toMatchObject({
			activity: { kind: "asked", text: "Fix the build" },
		});
		expect(agentRowModel({ ...base, hostWait }).status).toBeUndefined();
	});

	it("gives a start that waits for an answer about its folder the attention dot, and a failed one its own (#3460)", () => {
		const facts = { agentId: "a", title: "t", state: "waiting" as const, stateUnreported: true };
		expect(agentRowModel({ ...facts, needsPerson: { reason: "folder_trust" } }).dot).toMatchObject({ state: "input", unnamed: true });
		expect(agentRowModel({ ...facts, needsPerson: { reason: "start_failed" } }).dot.state).toBe("waiting");
	});

	it("marks an unreported quiet state as unnamed on the dot", () => {
		const row = agentRowModel({
			agentId: "shell:1",
			title: "app",
			state: "waiting",
			stateUnreported: true,
		});
		expect(row.dot).toEqual({
			state: "waiting",
			unread: false,
			unnamed: true,
		});
	});
});
