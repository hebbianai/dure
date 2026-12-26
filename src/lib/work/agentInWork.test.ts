import { describe, expect, it } from "vitest";
import type { AgentApprovalChoice } from "@/lib/agents/approvalRequest";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { workOpeningOf, workRowKeyOf } from "@/lib/work/agentInWork";
import { agentFixture, managedAgentFixture } from "@/test/agentFixtures";

const runtime = (overrides: Partial<HmuxAgentRuntimeState> = {}): HmuxAgentRuntimeState => ({
	terminalEpoch: "epoch-1",
	revision: "1",
	observedThroughOutputSeq: "1",
	lifecycle: "running",
	activity: "waiting",
	attention: "none",
	source: "provider_event",
	...overrides,
});

const approval = (choices: AgentApprovalChoice[]) =>
	runtime({
		attention: "approval_required",
		attentionId: "attention-1",
		approvalRequest: { toolName: "Bash", summary: "cargo test", choices, dialogName: "approve Bash: cargo test" },
	});

const question = (dialogName?: string) =>
	runtime({
		attention: "input_required",
		attentionId: "attention-2",
		questionRequest: {
			questions: [{ question: "Which database?", options: [{ label: "Postgres" }, { label: "SQLite" }] }],
			...(dialogName ? { dialogName } : {}),
		},
	});

const terminal = managedAgentFixture({ id: "agent-a" });
const chat = agentFixture({
	id: "agent-c",
	interactionProfile: {
		schemaVersion: 1,
		kind: "structured_protocol",
		backendProfileId: "local",
		interactionSessionId: "session-c",
	},
	sessionKind: "pty",
});

describe("what of an agent Work opens (#3113, #4173)", () => {
	it("opens the conversation whose card answers the request", () => {
		expect(workOpeningOf(terminal, approval(["approve", "deny"]))).toBe("conversation");
		expect(workOpeningOf(terminal, question("question dialog"))).toBe("conversation");
	});

	it("opens the terminal for a request only that answers", () => {
		expect(workOpeningOf(terminal, approval([]))).toBe("terminal");
		// A question whose dialog the Host doesn't name: its card leads there.
		expect(workOpeningOf(terminal, question())).toBe("terminal");
	});

	it("opens the terminal for a wait no card shows", () => {
		// A trust prompt or a sign-in: the Host names the wait, not a request.
		expect(workOpeningOf(terminal, runtime({ attention: "input_required", attentionId: "trust-1" }))).toBe("terminal");
		expect(workOpeningOf(terminal, runtime({ attention: "error", attentionId: "sign-in-1" }))).toBe("terminal");
	});

	it("opens the conversation of one whose session ended, which has no terminal to answer in", () => {
		expect(workOpeningOf(terminal, { ...approval([]), lifecycle: "exited" })).toBe("conversation");
	});

	it("opens the conversation of a terminal agent that asks nothing, and of one whose state is not read yet", () => {
		expect(workOpeningOf(terminal, runtime())).toBe("conversation");
		expect(workOpeningOf(terminal, undefined)).toBe("conversation");
	});

	it("opens the conversation of a Chat agent, whose cards answer there as in its Chat", () => {
		expect(workOpeningOf(chat, undefined)).toBe("conversation");
	});

	it("opens nothing of an agent that names no runtime of its own", () => {
		expect(workOpeningOf(agentFixture({ id: "legacy" }), question("question dialog"))).toBe(undefined);
	});
});

describe("the row of an agent in Work", () => {
	it("is keyed by its backend and its id", () => {
		expect(workRowKeyOf(terminal)).toBe("local\nagent-a");
	});
});
