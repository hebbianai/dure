import { describe, expect, it } from "vitest";
import type { AgentApprovalChoice } from "@/lib/agents/approvalRequest";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import { agentWorkPlace, workOpensAgent, workRowKeyOf } from "@/lib/work/agentInWork";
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

describe("whether Work opens an agent (#3113)", () => {
	it("opens a terminal agent whose request Work's card answers", () => {
		expect(workOpensAgent(terminal, approval(["approve", "deny"]))).toBe(true);
		expect(workOpensAgent(terminal, question("question dialog"))).toBe(true);
	});

	it("opens the pane of a terminal agent whose request only its terminal answers", () => {
		expect(workOpensAgent(terminal, approval([]))).toBe(false);
		// A question whose dialog the Host doesn't name: its card leads there.
		expect(workOpensAgent(terminal, question())).toBe(false);
	});

	it("opens the pane of a terminal agent waiting on what no card shows", () => {
		// A trust prompt or a sign-in: the Host names the wait, not a request.
		expect(workOpensAgent(terminal, runtime({ attention: "input_required", attentionId: "trust-1" }))).toBe(false);
		expect(workOpensAgent(terminal, runtime({ attention: "error", attentionId: "sign-in-1" }))).toBe(false);
	});

	it("opens a terminal agent that asks nothing, and one whose state is not read yet", () => {
		expect(workOpensAgent(terminal, runtime())).toBe(true);
		expect(workOpensAgent(terminal, undefined)).toBe(true);
	});

	it("opens a Chat agent, whose cards answer in Work as in its Chat", () => {
		expect(workOpensAgent(chat, undefined)).toBe(true);
	});

	it("opens the pane of an agent that names no runtime of its own", () => {
		expect(workOpensAgent(agentFixture({ id: "legacy" }), question("question dialog"))).toBe(false);
	});
});

describe("the place of an agent's conversation in Work", () => {
	const direct = (key: string, conversation: string, agentId: string, profile = "local") =>
		({
			key,
			conversation,
			source: { profile },
			with: [{ kind: "agent", agentId, name: agentId }],
		}) as unknown as DirectConversation;
	const organizationOf = (profile: string) => (profile === "local" ? "org-local" : undefined);

	it("is the newest conversation with the agent on its backend", () => {
		const rows = [direct("k1", "cnv-new", "agent-a"), direct("k2", "cnv-old", "agent-a"), direct("k3", "cnv-b", "agent-b")];
		expect(agentWorkPlace(terminal, { rows, organizationOf })).toEqual({
			organization: "org-local",
			conversation: "cnv-new",
		});
	});

	it("is none before the list read a conversation with it, or its backend's workspace", () => {
		expect(agentWorkPlace(terminal, { rows: [direct("k3", "cnv-b", "agent-b")], organizationOf })).toBeUndefined();
		expect(
			agentWorkPlace(terminal, { rows: [direct("k1", "cnv-a", "agent-a")], organizationOf: () => undefined }),
		).toBeUndefined();
	});

	it("is not a conversation another backend keeps with an agent of the same id", () => {
		const rows = [direct("k1", "cnv-elsewhere", "agent-a", "server-1")];
		expect(agentWorkPlace(terminal, { rows, organizationOf })).toBeUndefined();
	});

	it("matches the agent's row in the list", () => {
		expect(workRowKeyOf(terminal)).toBe("local\nagent-a");
	});
});
