import { describe, expect, it, vi } from "vitest";
import {
	type AdmitPermission,
	homeChatRequestFor,
	inlineChatQuestion,
	permissionAnswer,
	permissionRules,
	permissionTitle,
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
	it("gates permission answers through admitPermission, skips it for questions, and maps outcomes", async () => {
		const act = vi.fn(async () => ({ state: "done" as const }));
		const admitted = vi.fn();
		const admitPermission: AdmitPermission = async (id, send) => {
			admitted(id);
			return send();
		};

		expect(
			await sendAgentChatAnswer(
				"req-1",
				{ kind: "permission", allow: true, shown: { scope: "once" } },
				{ act, actionId: () => "a-1", admitPermission },
			),
		).toEqual({ state: "done" });
		expect(admitted).toHaveBeenCalledTimes(1);
		expect(act).toHaveBeenCalledWith({
			kind: "answer",
			actionId: "a-1",
			requestId: "req-1",
			answer: { kind: "permission", allow: true, shown: { scope: "once" } },
		});

		expect(
			await sendAgentChatAnswer(
				"q-1",
				{ kind: "question", answers: { db: "Postgres" } },
				{ act, actionId: () => "a-2", admitPermission },
			),
		).toEqual({ state: "done" });
		expect(admitted).toHaveBeenCalledTimes(1);

		const cancelled = await sendAgentChatAnswer(
			"req-2",
			{ kind: "permission", allow: false },
			{ act, actionId: () => "a-3", admitPermission: async () => undefined },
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
	});
});
