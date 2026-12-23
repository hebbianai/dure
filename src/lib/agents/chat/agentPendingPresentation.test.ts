import { describe, expect, it } from "vitest";
import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import {
	buildPendingQuestionAnswers,
	PENDING_REQUEST_DISPLAY_STATE,
	parsePendingPermissionPresentation,
	parsePendingQuestions,
	parsePendingReconnect,
	pendingRequestHeading,
	pendingRequestLine,
	permissionSaysMore,
	presentPendingAnswer,
	questionSaysMore,
} from "@/lib/agents/chat/agentPendingPresentation";
import { t } from "@/lib/i18n";

describe("agent pending-request presentation", () => {
	it("marks every pending request with the needs-you state its agent's row shows", () => {
		expect(PENDING_REQUEST_DISPLAY_STATE).toEqual({
			permission: "blocked",
			question: "input",
		});
		for (const state of Object.values(PENDING_REQUEST_DISPLAY_STATE)) {
			expect(AGENT_STATUS_MARK[state].tone).toBe("attention");
		}
	});

	it("projects provider permission copy without treating it as approval authority", () => {
		expect(
			parsePendingPermissionPresentation({
				presentation: {
					blockedPath: "/workspace/private",
					description: "Claude will read one file",
					title: "Read file",
				},
				toolName: "Read",
			}),
		).toEqual({
			blockedPath: "/workspace/private",
			description: "Claude will read one file",
			title: "Read file",
		});
	});

	it("reads a connector to reconnect with the host its page is on", () => {
		const reconnect = (url: unknown, connector: unknown = "GitHub") =>
			parsePendingReconnect({
				presentation: { description: "Reconnect GitHub on ChatGPT." },
				reconnect: { connector, url },
			});
		expect(reconnect("https://chatgpt.com/apps/github/connector_1")).toEqual({
			connector: "GitHub",
			host: "chatgpt.com",
			message: "Reconnect GitHub on ChatGPT.",
			url: "https://chatgpt.com/apps/github/connector_1",
		});
		// The host is what the browser goes to, however the address is written.
		expect(reconnect("https://chatgpt.com.example.test/apps")?.host).toBe(
			"chatgpt.com.example.test",
		);
		expect(reconnect("https://сhatgpt.com/apps")?.host).toBe(
			"xn--hatgpt-hrf.com",
		);
		expect(reconnect("https://chatgpt.com:8443/apps")?.host).toBe(
			"chatgpt.com:8443",
		);
		for (const url of [
			"http://chatgpt.com/apps",
			"https://chatgpt.com@example.test/apps",
			"https://me:secret@example.test/apps",
			"javascript:alert(1)",
			"file:///etc/passwd",
			"dure://open",
			"chatgpt.com/apps",
			"",
			undefined,
			7,
		]) {
			expect(reconnect(url), String(url)).toBeUndefined();
		}
		expect(reconnect("https://chatgpt.com/apps", " ")).toBeUndefined();
		expect(parsePendingReconnect({ input: { questions: [] } })).toBeUndefined();
		expect(parsePendingReconnect(null)).toBeUndefined();
	});

	it("says which connector an answer was about", () => {
		const payload = {
			reconnect: { connector: "GitHub", url: "https://chatgpt.com/apps" },
		};
		expect(
			presentPendingAnswer({ kind: "question", payload }, { decision: "allow" }),
		).toEqual({ decision: "allow", questions: [], reconnect: "GitHub" });
	});

	it("sorts the files a request changes as the backend placed them", () => {
		const files = (presentation: object) =>
			parsePendingPermissionPresentation({ presentation }).files;
		const none = { outside: [], inside: [], moreOutside: 0, moreInside: 0 };
		expect(files({})).toBeUndefined();
		expect(files({ files: [] })).toEqual(none);
		// A backend that predates the list: nobody can tell the files.
		const old = parsePendingPermissionPresentation({
			presentation: { whole: true },
			providerRequest: { method: "item/fileChange/requestApproval" },
		});
		expect(old).toEqual({ files: none });
		expect(
			files({
				files: [
					{
						path: "/w/link",
						target: "/etc/a",
						change: "add",
						outsideWorkspace: true,
					},
					{
						path: "/w/b",
						change: "rewrite",
						movedTo: "/w/c",
						movedToTarget: "/w/d",
					},
					{ path: " " },
				],
				moreFilesOutside: 2,
				moreFilesInside: "7",
			}),
		).toEqual({
			outside: [{ path: "/w/link", target: "/etc/a", change: "add" }],
			inside: [
				{
					path: "/w/b",
					change: "update",
					movedTo: "/w/c",
					movedToTarget: "/w/d",
				},
			],
			// One without a path is one nobody could place.
			moreOutside: 3,
			moreInside: 0,
		});
	});

	it("says that a request is whole, and how long Allow holds, only when the backend does", () => {
		const parse = (presentation: unknown) =>
			parsePendingPermissionPresentation({ presentation });
		expect(parse({ whole: true, allowScope: "turn" })).toEqual({
			whole: true,
			allowScope: "turn",
		});
		expect(parse({ whole: "yes", allowScope: "session" })).toEqual({});
		expect(parse({ files: [], wholeWithFiles: true }).whole).toBe(true);
		expect(parse({})).toEqual({});
	});

	it("preserves AskUserQuestion controls without leaking them into the common contract", () => {
		expect(
			parsePendingQuestions({
				input: {
					questions: [
						{
							allowOther: true,
							header: "Stack",
							multiSelect: true,
							options: [
								{ description: "Local", label: "SQLite" },
								{ description: "Remote", label: "Postgres" },
							],
							question: "Which databases should we use?",
						},
					],
				},
			}),
		).toEqual([
			{
				allowOther: true,
				header: "Stack",
				id: "Which databases should we use?",
				isSecret: false,
				multiSelect: true,
				options: [
					{ description: "Local", label: "SQLite" },
					{ description: "Remote", label: "Postgres" },
				],
				question: "Which databases should we use?",
			},
		]);
	});

	it("preserves provider question IDs and secret-input policy", () => {
		expect(
			parsePendingQuestions({
				input: {
					questions: [
						{
							id: "token",
							isSecret: true,
							options: [],
							question: "Value?",
						},
					],
				},
			}),
		).toEqual([
			{
				allowOther: true,
				id: "token",
				isSecret: true,
				multiSelect: false,
				options: [],
				question: "Value?",
			},
		]);
	});

	it("builds answers with exact question text for selections and Other", () => {
		const questions = parsePendingQuestions({
			input: {
				questions: [
					{
						allowOther: true,
						multiSelect: true,
						options: [{ label: "A" }, { label: "B" }],
						question: "Pick values",
					},
					{
						allowOther: true,
						multiSelect: false,
						options: [{ label: "Known" }],
						question: "Name one",
					},
				],
			},
		});
		if (!questions) throw new Error("question fixture did not parse");

		expect(
			buildPendingQuestionAnswers(
				questions,
				{ 0: new Set([1, 0]), 1: new Set([0]) },
				{ 1: "  Custom  " },
			),
		).toEqual({ "Name one": "  Custom  ", "Pick values": "A, B" });
		expect(
			buildPendingQuestionAnswers(questions, { 0: new Set([0]) }, {}),
		).toBeUndefined();
	});

	it("preserves an exact __proto__ question key as answer data", () => {
		const questions = parsePendingQuestions({
			input: {
				questions: [{ options: [], question: "__proto__" }],
			},
		});
		if (!questions) throw new Error("question fixture did not parse");

		const answers = buildPendingQuestionAnswers(questions, {}, { 0: "safe" });
		expect(Object.entries(answers ?? {})).toEqual([["__proto__", "safe"]]);
	});

	it("keys provider answers by stable IDs even when question text repeats", () => {
		const questions = parsePendingQuestions({
			input: {
				questions: [
					{ id: "first", options: [], question: "Value?" },
					{ id: "second", options: [], question: "Value?" },
				],
			},
		});
		if (!questions) throw new Error("question fixture did not parse");

		expect(
			buildPendingQuestionAnswers(questions, {}, { 0: "A", 1: "B" }),
		).toEqual({ first: "A", second: "B" });
	});

	it("tells a request that says more than its card from one that does not", () => {
		const presentation = { title: "Allow Bash?", description: "cargo test" };
		const asks = (payload: object) =>
			permissionSaysMore({ ...payload, presentation }, "Allow Bash?", [
				"cargo test",
				undefined,
			]);
		expect(asks({ toolName: "Bash" })).toBe(false);
		expect(asks({ toolName: "Bash", input: { summary: "cargo test" } })).toBe(
			false,
		);
		for (const more of [
			{ toolName: "Read" },
			{ toolName: "Bash", input: { command: "cargo" } },
			{ toolName: "Bash", input: { summary: "cargo test", timeout: 5 } },
			{ toolName: "Bash", input: { summary: "cargo test", nested: ["x"] } },
			{ toolName: "Bash", suggestions: [{ type: "addRules" }] },
		]) {
			expect(asks(more)).toBe(true);
		}
		expect(permissionSaysMore("opaque", undefined, [])).toBe(true);
	});

	it("tells a question that says more than its card from one that does not", () => {
		const question = {
			question: "Which database?",
			header: "Database",
			options: [{ label: "SQLite", description: "One file" }],
			multiSelect: false,
			allowOther: true,
		};
		const asks = (input: object, more: object = {}) =>
			questionSaysMore({ input, ...more });
		expect(asks({ questions: [question] })).toBe(false);
		for (const [input, more] of [
			[{ questions: [question] }, { toolName: "AskUserQuestion" }],
			[{ questions: [question], metadata: { source: "x" } }, {}],
			[{ questions: [{ ...question, preview: "<b>x</b>" }] }, {}],
			[
				{
					questions: [
						{ ...question, options: [{ label: "SQLite", preview: "x" }] },
					],
				},
				{},
			],
		] as const) {
			expect(asks(input, more)).toBe(true);
		}
		expect(questionSaysMore({ input: { questions: [] } })).toBe(true);
		expect(questionSaysMore("opaque")).toBe(true);
	});

	it("refuses malformed opaque question payloads", () => {
		expect(
			parsePendingQuestions({
				input: { questions: [{ options: [], question: "" }] },
			}),
		).toBeUndefined();
	});

	it("heads a waiting request with what it asks for", () => {
		const heading = (kind: "permission" | "question", payload: unknown) =>
			pendingRequestHeading({ kind, payload });
		expect(heading("permission", { toolName: "ExitPlanMode", input: {} })).toBe(
			t("agents.chat.planApprovalTitle"),
		);
		expect(
			heading("permission", {
				presentation: { title: "Read file" },
				toolName: "Read",
			}),
		).toBe("Read file");
		// Its tool's name where its provider gave no title, and where the
		// request names neither, that a permission is needed.
		expect(heading("permission", { toolName: "Read" })).toBe("Read");
		expect(heading("permission", { input: { path: "/workspace" } })).toBe(
			t("agents.chat.permissionRequired"),
		);
		expect(
			heading("question", {
				reconnect: {
					connector: "GitHub",
					url: "https://chatgpt.com/apps/github/connector_1",
				},
			}),
		).toBe(t("agents.chat.reconnect.title", { connector: "GitHub" }));
		expect(
			heading("question", {
				input: { questions: [{ options: [], question: "Which one?" }] },
			}),
		).toBe(t("agents.chat.questionRequired"));
	});

	it("says that a permission is required before the title of one, where no card shows the request", () => {
		const line = (kind: "permission" | "question", payload: unknown) => pendingRequestLine({ kind, payload });
		const required = t("agents.chat.permissionRequired");
		// A title alone says nothing without the card's buttons.
		expect(line("permission", { toolName: "Bash" })).toBe(`${required} · Bash`);
		expect(line("permission", { presentation: { title: "Read file" }, toolName: "Read" })).toBe(
			`${required} · Read file`,
		);
		// Those words once where the request names nothing.
		expect(line("permission", { input: { path: "/workspace" } })).toBe(required);
	});

	it("calls a plan, a question and a reconnection by their card's heading where no card shows them", () => {
		const line = (kind: "permission" | "question", payload: unknown) => pendingRequestLine({ kind, payload });
		expect(line("permission", { toolName: "ExitPlanMode", input: {} })).toBe(t("agents.chat.planApprovalTitle"));
		expect(line("question", { input: { questions: [{ options: [], question: "Which one?" }] } })).toBe(
			t("agents.chat.questionRequired"),
		);
		expect(
			line("question", { reconnect: { connector: "GitHub", url: "https://chatgpt.com/apps/github/connector_1" } }),
		).toBe(t("agents.chat.reconnect.title", { connector: "GitHub" }));
	});
});
