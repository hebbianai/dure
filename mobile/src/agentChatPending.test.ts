import diffCases from "../../crates/dure-app/phone-hub/testdata/chat-diffs-v1.json";
import { describe, expect, it, vi } from "vitest";
import { openedDiffs } from "./agentChatFiles";
import {
	canAllowPermission,
	hasOptionDescriptions,
	homeChatRequestFor,
	inlineChatQuestion,
	optionDescription,
	permissionAnswer,
	permissionRules,
	permissionTitle,
	questionOptionButton,
	sendAgentChatAnswer,
	singleChoiceAnswer,
} from "./agentChatPending";
import type { AgentChatPending, AgentChatQuestion } from "./agentChatPendingWire";
import { t } from "./i18n";

const singleQuestion = (overrides: Partial<AgentChatQuestion> = {}): AgentChatQuestion => ({
	id: "db",
	question: "Which database?",
	options: [{ label: "SQLite" }, { label: "Postgres" }],
	multi_select: false,
	allow_other: true,
	is_secret: false,
	...overrides,
});

describe("permissionRules and permissionAnswer", () => {
	const base = (overrides: object = {}): Extract<AgentChatPending, { kind: "permission" }> => ({
		request_id: "req-1",
		kind: "permission",
		tool_name: "Bash",
		display_name: "Run command",
		summary: "cargo test -p dure",
		whole: true,
		...overrides,
	});

	it("allows whole requests for known scopes and builds the matching shown payload", () => {
		const once = permissionRules(base());
		expect(once).toMatchObject({
			toolName: "Bash",
			summary: "cargo test -p dure",
			scope: "once",
			withFiles: false,
			allowLabel: "agentChat.permission.allow",
			allowable: true,
		});
		expect(permissionTitle(once, false)).toBe(t("agentChat.permission.named", { tool: "Bash" }));
		expect(permissionAnswer(once, true)).toEqual({
			kind: "permission",
			allow: true,
			shown: { scope: "once" },
		});
		expect(permissionAnswer(once, false)).toEqual({ kind: "permission", allow: false });

		const turn = permissionRules(base({ allow_scope: "turn" }));
		expect(turn.allowable).toBe(true);
		expect(turn.allowLabel).toBe("agentChat.permission.allowForTurn");
		expect(permissionAnswer(turn, true)).toEqual({
			kind: "permission",
			allow: true,
			shown: { scope: "turn" },
		});
	});

	it("refuses Allow whenever the phone did not show the whole request (#1735)", () => {
		const hidden = String.fromCodePoint(0x200b);
		for (const patch of [
			{ whole: false },
			{ whole: undefined },
			{ summary: undefined },
			{ allow_scope: "week" },
			{ summary: `cargo${hidden} test` },
			{ summary: "x".repeat(3000) },
		]) {
			expect(permissionRules(base(patch)).allowable, JSON.stringify(patch).slice(0, 60)).toBe(false);
		}
	});

	it.each(diffCases)("agrees with the hub on $change case %#", ({ change, diff, shown }) => {
		const rules = permissionRules(base({
			whole: false, whole_with_files: true, summary: undefined,
			files: [{ path: "example", change, diff }],
		}));
		expect(rules.allowable).toBe(shown);
		expect(rules.withDiffs).toBe(shown);
	});

	it("cannot build a diff proof from the wire alone while a file is folded", () => {
		const rules = permissionRules(base({
			whole: false, whole_with_files: true,
			files: [{ path: "a", change: "update", diff: "+line\n".repeat(13) }],
		}));
		expect(permissionAnswer(rules, true)).toBeUndefined();
		expect(permissionAnswer(rules, false)).toEqual({ kind: "permission", allow: false });
	});

	it("checks the opened changes of this exact request again at the press", () => {
		const pending = base({
			whole: false, whole_with_files: true,
			files: [{ path: "a", change: "update", diff: "+line\n".repeat(13) }],
		});
		const rules = permissionRules(pending);
		const { changes } = openedDiffs().forRequest(pending.request_id, pending);
		expect(permissionAnswer(rules, true, changes)).toBeUndefined();
		changes.showAll();
		expect(permissionAnswer(rules, true, changes)).toMatchObject({ shown: { diffs: true } });
		const other = permissionRules({ ...pending, request_id: "other" });
		expect(permissionAnswer(other, true, changes)).toBeUndefined();
		pending.files![0].diff = "+replacement\n".repeat(13);
		expect(permissionAnswer(rules, true, changes)).toBeUndefined();
	});

	it("attests to every diff only for a complete card from the computer", () => {
		const file = { path: "a", change: "update", diff: "+new\n" };
		const complete = { whole: false, whole_with_files: true, summary: undefined, files: [file] };
		const pending = base(complete);
		const rules = permissionRules(pending);
		const { changes } = openedDiffs().forRequest(pending.request_id, pending);
		expect(rules.allowable).toBe(true);
		expect(permissionAnswer(rules, true, changes)).toMatchObject({ shown: { scope: "once", files: true, diffs: true } });
		for (const patch of [
			{ whole_with_files: false }, { whole: true }, { more_files: 1 }, { allow_scope: "turn" },
			{ files: [file, { ...file, diff: undefined }] },
			{ files: [{ ...file, change: "unknown" }] },
			{ files: [{ ...file, diff: "" }] }, { files: [{ ...file, diff: "+a\u202eb" }] },
		]) {
			expect(permissionRules(base({ ...complete, summary: "Reason", ...patch })).allowable).toBe(false);
		}
	});

	it("allows file-change requests whole with outside files only for scope once", () => {
		const outside = { path: "/tmp/out.txt", change: "add", outside_workspace: true };
		const ok = permissionRules(
			base({
				tool_name: null,
				display_name: null,
				summary: "[]",
				whole: false,
				whole_with_files: true,
				files: [outside],
			}),
		);
		expect(ok.allowable).toBe(true);
		expect(ok.withFiles).toBe(true);
		expect(permissionTitle(ok, true)).toBe(t("agentChat.permission.files"));
		expect(permissionAnswer(ok, true)).toEqual({
			kind: "permission",
			allow: true,
			shown: { scope: "once", files: true },
		});

		expect(
			permissionRules(
				base({ summary: "[]", whole: false, whole_with_files: true, allow_scope: "turn", files: [outside] }),
			).allowable,
		).toBe(false);
		expect(
			permissionRules(
				base({
					summary: "[]",
					whole: false,
					whole_with_files: true,
					files: [{ ...outside, change: "unknown" }],
				}),
			).allowable,
		).toBe(false);
	});
});

describe("inlineChatQuestion and homeChatRequestFor", () => {
	it("accepts a single-choice question with non-empty options and builds its answer", () => {
		const pending: AgentChatPending = {
			request_id: "q-1",
			kind: "question",
			questions: [singleQuestion()],
		};
		const question = inlineChatQuestion(pending);
		expect(question?.id).toBe("db");
		expect(singleChoiceAnswer(question!, 1)).toEqual({
			kind: "question",
			answers: { db: "Postgres" },
		});
	});

	it("rejects any other question shape so it opens the chat", () => {
		for (const questions of [
			[],
			[singleQuestion(), singleQuestion({ id: "cache", question: "Which cache?" })],
			[singleQuestion({ multi_select: true })],
			[singleQuestion({ is_secret: true })],
			[singleQuestion({ options: [] })],
			[singleQuestion({ options: [{ label: "   " }] })],
		]) {
			expect(inlineChatQuestion({ request_id: "q", kind: "question", questions })).toBeUndefined();
		}
		expect(inlineChatQuestion({ request_id: "r", kind: "reconnect", connector: "GitHub", url: "https://a.test" })).toBeUndefined();
		expect(inlineChatQuestion({ request_id: "u", kind: "unknown" })).toBeUndefined();
	});

	it("matches wait status to the first pending request of that kind without skipping an earlier complex question", () => {
		const permission: AgentChatPending = {
			request_id: "p-1",
			kind: "permission",
			tool_name: "Bash",
			summary: "ls",
			whole: true,
		};
		const complex: AgentChatPending = {
			request_id: "q-multi",
			kind: "question",
			questions: [singleQuestion({ multi_select: true })],
		};
		const simple: AgentChatPending = {
			request_id: "q-one",
			kind: "question",
			questions: [singleQuestion()],
		};

		expect(homeChatRequestFor("approval", [simple, permission])).toMatchObject({
			kind: "permission",
			pending: permission,
		});
		expect(homeChatRequestFor("input", [permission, simple])).toMatchObject({
			kind: "question",
			pending: simple,
		});
		// Does not jump over an earlier multi-select question to answer a later one.
		expect(homeChatRequestFor("input", [complex, simple])).toBeUndefined();
		expect(homeChatRequestFor("error", [permission, simple])).toBeUndefined();
	});
});

describe("sendAgentChatAnswer", () => {
	it("says what became of an answer: landed, turned down at the approval sheet, refused, or not reached", async () => {
		const act = vi.fn(async () => ({ state: "done" as const }));

		expect(
			await sendAgentChatAnswer(
				"req-1",
				{ kind: "permission", allow: true, shown: { scope: "once" } },
				{ act, actionId: () => "a-1" },
			),
		).toEqual({ state: "done" });
		expect(act).toHaveBeenCalledWith({
			kind: "answer",
			actionId: "a-1",
			requestId: "req-1",
			answer: { kind: "permission", allow: true, shown: { scope: "once" } },
		});

		const cancelled = await sendAgentChatAnswer(
			"req-2",
			{ kind: "permission", allow: false },
			{ act: async () => undefined, actionId: () => "a-3" },
		);
		expect(cancelled).toEqual({ state: "cancelled" });

		const refused = await sendAgentChatAnswer(
			"req-3",
			{ kind: "permission", allow: true, shown: { scope: "once" } },
			{
				act: vi.fn(async () => ({ state: "refused" as const, code: "rejected" as const, detail: "Policy denied" })),
				actionId: () => "a-4",
			},
		);
		expect(refused).toEqual({
			state: "failed",
			notice: { key: "agentChat.refused.rejected", values: { detail: "Policy denied" }, giveBack: false },
		});

		const unreachable = await sendAgentChatAnswer(
			"req-4",
			{ kind: "question", answers: { db: "SQLite" } },
			{ act: vi.fn(async () => Promise.reject(new Error("offline"))), actionId: () => "a-5" },
		);
		expect(unreachable).toEqual({
			state: "failed",
			notice: { key: "agentChat.notReached", giveBack: false },
		});

		const answerOnComputer = await sendAgentChatAnswer(
			"req-5",
			{ kind: "permission", allow: true, shown: { scope: "once" } },
			{
				act: vi.fn(async () => ({
					state: "refused" as const,
					code: "rejected" as const,
					reason: "answer_on_computer",
				})),
				actionId: () => "a-6",
			},
		);
		expect(answerOnComputer).toEqual({
			state: "failed",
			notice: { key: "agentChat.refused.answerOnComputer", giveBack: false },
			answerOnComputer: true,
		});
	});
});

describe("option descriptions and computer-only refusal (#3560)", () => {
	it("draws an option's description whole inside its button without relying on hover title", () => {
		expect(optionDescription({ label: "SQLite", description: "  " })).toBeUndefined();
		expect(hasOptionDescriptions([{ label: "SQLite" }, { label: "Postgres", description: "Managed" }])).toBe(true);
		expect(hasOptionDescriptions([{ label: "SQLite" }, { label: "Postgres" }])).toBe(false);

		const plain = questionOptionButton({ label: "SQLite" }, "needs-you");
		expect(plain.className).toBe("needs-you__option");
		expect(plain.textContent).toBe("SQLite");
		expect(plain.title).toBe("");

		const described = questionOptionButton(
			{ label: "Postgres", description: "Use the shared production cluster with read replicas." },
			"agent-chat",
		);
		expect(described.className).toBe("agent-chat__option agent-chat__option--described");
		expect(described.title).toBe("");
		expect(described.querySelector(".agent-chat__option-label")?.textContent).toBe("Postgres");
		expect(described.querySelector(".agent-chat__option-description")?.textContent).toBe(
			"Use the shared production cluster with read replicas.",
		);
	});

	it("drops Allow once the computer refused it for that request", () => {
		const rules = permissionRules({
			request_id: "req-1",
			kind: "permission",
			tool_name: "Bash",
			summary: "npm publish",
			whole: true,
		});
		expect(canAllowPermission(rules, false)).toBe(true);
		expect(canAllowPermission(rules, true)).toBe(false);
	});
});
