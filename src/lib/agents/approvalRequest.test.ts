import { describe, expect, it } from "vitest";
import alwaysVector from "../../../src-tauri/testdata/approval-request-always-v1.json";
import {
	type AgentApprovalRequest,
	approvalUnshown,
	parseAgentApprovalRequest,
	pendingApproval,
} from "@/lib/agents/approvalRequest";

const request: AgentApprovalRequest = {
	toolName: "Bash",
	summary: "cargo test",
	choices: ["approve", "approve_always", "deny"],
	dialogName: "approve Bash: cargo test",
};

const asking = {
	lifecycle: "running",
	attention: "approval_required",
	attentionId: "attention-3",
	approvalRequest: request,
};

describe("parseAgentApprovalRequest", () => {
	it("reads the tool, its input summary and the offered answers", () => {
		for (const asked of [
			{
				toolName: "Bash",
				summary: "cargo test\n  --all",
				choices: ["approve", "approve_always", "deny"],
				dialogName: "approve Bash: cargo test --all",
				whole: true,
			},
			{
				toolName: "Read",
				choices: ["approve", "deny"],
				dialogName: "approve Read: a",
			},
		]) {
			expect(parseAgentApprovalRequest(asked)).toEqual(asked);
		}
	});

	it("offers no answer while the Host names no dialog on the terminal", () => {
		const asked = { toolName: "Bash", summary: "ls" };
		for (const said of [
			// A Host that predates the name, or reads another dialog.
			{ choices: ["approve", "deny"] },
			{ choices: ["approve", "deny"], dialogName: null },
			{ choices: ["approve", "deny"], dialogName: "" },
			{ choices: ["approve", "deny"], dialogName: "two\nlines" },
			{ choices: ["approve", "deny"], dialogName: "x".repeat(2049) },
			// The phone's hub, which leaves the choices out itself.
			{ choices: [] },
			{ choices: [], dialogName: "approve Bash: ls" },
		]) {
			expect(parseAgentApprovalRequest({ ...asked, ...said })).toEqual({
				...asked,
				choices: [],
			});
		}
	});

	it("drops formatting characters that could reorder what is approved", () => {
		expect(
			parseAgentApprovalRequest({
				toolName: "Bash",
				summary: "rm ‮fdp.txt",
				choices: ["approve", "deny"],
			})?.summary,
		).toBe("rm fdp.txt");
	});

	it("is the whole request only when its reporter says so and nothing was taken out", () => {
		for (const [toolName, summary, whole] of [
			["Write", "/tmp/a", undefined],
			["Write", "/tmp/a", false],
			["Write", "/tmp/a", "yes"],
			["Bash", "rm \u202efdp.txt", true],
			["Bash", "\u200b", true],
			["Ba\u200bsh", "ls", true],
		]) {
			expect(
				parseAgentApprovalRequest({
					toolName,
					summary,
					choices: ["approve", "deny"],
					whole,
				}),
			).not.toHaveProperty("whole");
		}
	});

	it("offers what Always allow saves only beside its dialog, as it is saved", () => {
		const asked = {
			toolName: "Bash",
			summary: "npm run build",
			choices: ["approve", "deny"],
			dialogName: "approve Bash: npm run build",
		};
		// Kept as it is, however much it allows.
		for (const alwaysRule of [
			"Bash(npm run *)",
			"Bash(*)",
			"Bash(/opt/tools/*)",
			"Bash(cd /srv/app && *)",
		]) {
			expect(parseAgentApprovalRequest({ ...asked, alwaysRule })).toEqual({
				...asked,
				alwaysRule,
			});
		}
		for (const alwaysRule of [
			"",
			" ",
			"Bash(npm\nrun *)",
			"Bash(npm run \u202e*)",
			"x".repeat(2049),
			7,
		]) {
			expect(
				parseAgentApprovalRequest({ ...asked, alwaysRule }),
			).not.toHaveProperty("alwaysRule");
		}
		expect(
			parseAgentApprovalRequest({
				...asked,
				dialogName: undefined,
				alwaysRule: "Bash(npm run *)",
			}),
		).not.toHaveProperty("alwaysRule");
	});

	it("says why the agent asks only beside its dialog, as one line", () => {
		const asked = {
			toolName: "Bash",
			summary: "cd build && rm -f *",
			choices: ["approve", "deny"],
			dialogName: "approve Bash: cd build && rm -f *",
		};
		const reason =
			"Dangerous rm operation on '*': Claude Code can't follow the directory changes in this command";
		expect(parseAgentApprovalRequest({ ...asked, reason })).toEqual({
			...asked,
			reason,
		});
		// Formatting characters are no part of what it says.
		expect(
			parseAgentApprovalRequest({
				...asked,
				reason: " Rule\u202e says to ask. ",
			}),
		).toEqual({ ...asked, reason: "Rule says to ask." });
		for (const reason of ["", " ", "two\nlines", "x".repeat(2049), 7]) {
			expect(
				parseAgentApprovalRequest({ ...asked, reason }),
			).not.toHaveProperty("reason");
		}
		expect(
			parseAgentApprovalRequest({
				...asked,
				dialogName: undefined,
				reason,
			}),
		).not.toHaveProperty("reason");
	});

	it("reads a newer Host's request with what Always allow saves, and its choices as before", () => {
		const parsed = parseAgentApprovalRequest(alwaysVector.approvalRequest);
		expect(parsed).toEqual(alwaysVector.approvalRequest);
		// A desktop that predates the rule offers the choices alone.
		expect(parsed?.choices).toEqual(["approve", "deny"]);
	});

	it("leaves anything malformed absent instead of failing the state", () => {
		for (const value of [
			undefined,
			null,
			"Bash",
			{ toolName: "", choices: ["approve", "deny"] },
			{ toolName: "Bash\u0007", choices: ["approve", "deny"] },
			{ toolName: "Bash", summary: "a\u001b[2J", choices: ["approve", "deny"] },
			{
				toolName: "Bash",
				summary: "x".repeat(2049),
				choices: ["approve", "deny"],
			},
			{ toolName: "Bash", choices: ["approve"] },
			{ toolName: "Bash", choices: ["approve", "deny", "deny"] },
			{ toolName: "Bash", choices: ["approve", "maybe", "deny"] },
		]) {
			expect(parseAgentApprovalRequest(value)).toBeUndefined();
		}
	});
});

describe("approvalUnshown", () => {
	const answered = {
		choices: ["approve", "deny"],
		dialogName: "approve",
	} as const;

	it("is the change, for a tool that changes the file its card names", () => {
		for (const toolName of ["Write", "Edit", "MultiEdit", "NotebookEdit"]) {
			expect(
				approvalUnshown({ toolName, summary: "/tmp/a.ts", ...answered }),
			).toBe("file_change");
		}
	});

	it("is something else for any other request nobody called whole", () => {
		for (const asked of [
			// What the page is read for.
			{ toolName: "WebFetch", summary: "https://example.com/notes" },
			// A command its reporter did not call whole, or an older Host's.
			{ toolName: "Bash", summary: "npm test" },
			// No file is shown, so the card cannot say that only the file is.
			{ toolName: "Write" },
			{ toolName: "write", summary: "/tmp/a.ts" },
		]) {
			expect(approvalUnshown({ ...asked, ...answered })).toBe("other");
		}
	});

	it("is nothing for a whole request, and for one answered in the terminal", () => {
		expect(approvalUnshown({ ...request, whole: true })).toBeUndefined();
		for (const toolName of ["Write", "WebFetch", "Bash"]) {
			expect(
				approvalUnshown({ toolName, summary: "/tmp/a.ts", choices: [] }),
			).toBeUndefined();
		}
	});
});

describe("pending approvals", () => {
	it("shows only a named approval whose provider said what it asks", () => {
		expect(pendingApproval(asking)).toEqual({
			attentionId: "attention-3",
			request,
		});
		for (const runtime of [
			{ ...asking, approvalRequest: undefined },
			{ ...asking, attentionId: undefined },
			{ ...asking, attention: "input_required" },
			{ ...asking, lifecycle: "exited" },
			undefined,
		]) {
			expect(pendingApproval(runtime)).toBeUndefined();
		}
	});
});
