import { describe, expect, it } from "vitest";
import type { AgentApprovalChoice } from "@/lib/agents/approvalRequest";
import { ANSWER_QUESTIONS_CAPABILITY } from "@/lib/agents/chat/nativeAgentQuestionAnswering";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { answersOnlyInTerminal, workRowKeyOf } from "@/lib/work/agentInWork";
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

describe("whether only an agent's own terminal takes the answer (#4173)", () => {
	it("is not so where Work's card takes it", () => {
		expect(answersOnlyInTerminal(terminal, approval(["approve", "deny"]))).toBe(false);
		expect(answersOnlyInTerminal(terminal, question("question dialog"))).toBe(false);
	});

	it("is so for a request whose card leads to the terminal", () => {
		expect(answersOnlyInTerminal(terminal, approval([]))).toBe(true);
		// A question whose dialog the Host doesn't name.
		expect(answersOnlyInTerminal(terminal, question())).toBe(true);
	});

	it("is not so for questions whose answers the Host takes, unless the backend is older", () => {
		const asks = question();
		const questions = asks.questionRequest?.questions ?? [];
		const whole = runtime({
			...asks,
			questionRequest: {
				questions: [...questions, { question: "Why?", options: [], otherAnswer: true }],
				takesAnswers: true,
			},
		});
		expect(answersOnlyInTerminal(terminal, whole)).toBe(false);
		useBackendCompatibilityStore.setState({
			profiles: [
				testDureBackendProfile("local", "local", {
					missingCapabilities: [ANSWER_QUESTIONS_CAPABILITY],
				}),
			],
		});
		expect(answersOnlyInTerminal(terminal, whole)).toBe(true);
		useBackendCompatibilityStore.setState({ profiles: [] });
	});

	it("is so for a wait no card shows", () => {
		// A trust prompt or a sign-in: the Host names the wait, not a request.
		expect(answersOnlyInTerminal(terminal, runtime({ attention: "input_required", attentionId: "trust-1" }))).toBe(true);
		expect(answersOnlyInTerminal(terminal, runtime({ attention: "error", attentionId: "sign-in-1" }))).toBe(true);
	});

	it("is not so for one that asks nothing, or whose session ended", () => {
		expect(answersOnlyInTerminal(terminal, runtime())).toBe(false);
		expect(answersOnlyInTerminal(terminal, { ...approval([]), lifecycle: "exited" })).toBe(false);
	});

	it("is not known before its state is read", () => {
		expect(answersOnlyInTerminal(terminal, undefined)).toBeUndefined();
	});

	it("is never so for a Chat agent, whose cards answer in Work as in its Chat", () => {
		expect(answersOnlyInTerminal(chat, undefined)).toBe(false);
	});
});

describe("the row of an agent in Work", () => {
	it("is keyed by its backend and its id", () => {
		expect(workRowKeyOf(terminal)).toBe("local\nagent-a");
	});
});
