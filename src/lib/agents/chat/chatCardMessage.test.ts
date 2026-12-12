import { describe, expect, it } from "vitest";
import type { AgentChatProviderResume } from "@/lib/agents/chat/agentChatSessionView";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationContract";
import { chatCardMessage } from "@/lib/agents/chat/chatCardMessage";
import { t } from "@/lib/i18n";
import { qaChatSessionView } from "@/qa/chatSessionViewFixture";

const lifecycle = (
	sequence: number,
	state: "session_ready" | "session_exited",
): AgentTimelineRowV1 => ({
	cursor: { epoch: "qa-timeline", sequence },
	item: {
		itemId: `lifecycle-${sequence}`,
		turnId: null,
		clientMessageId: null,
		providerMessageId: null,
		createdAtMs: sequence,
		body: { type: "lifecycle", state, detail: null },
	},
});
const session = (
	rows: AgentTimelineRowV1[],
	providerResume?: AgentChatProviderResume,
) =>
	qaChatSessionView({
		identity: {
			agentId: "agent-1",
			backendProfileId: "local",
			interactionSessionId: "interaction-1",
		},
		rows,
		providerResume,
	});
const ready = session([lifecycle(1, "session_ready")]);
const exitedRows = [lifecycle(1, "session_ready"), lifecycle(2, "session_exited")];
const exited = session(exitedRows);
const resume = {
	run: "resumeProvider",
	label: t("agents.chat.resumeSession"),
	pending: false,
} as const;

describe("chatCardMessage", () => {
	it("has nothing to say about a conversation that is there or just connecting", () => {
		expect(chatCardMessage(ready)).toBeUndefined();
		for (const phase of ["detached", "connecting"] as const) {
			expect(chatCardMessage({ phase, reconnecting: false })).toBeUndefined();
		}
	});

	it("says the session is gone and offers Resume", () => {
		expect(chatCardMessage(exited)).toEqual({
			text: t("workspace.statusCard.sessionEnded"),
			action: resume,
		});
	});

	it("waits for a running Resume and says what became of a failed one", () => {
		const asked = (state: "resuming" | "not_restarted") =>
			chatCardMessage(
				session(exitedRows, { exitItemId: "lifecycle-2", state }),
			);
		expect(asked("resuming")?.action).toMatchObject({
			label: t("agents.chat.resumingSession"),
			pending: true,
		});
		expect(asked("not_restarted")).toEqual({
			text: t("agents.chat.resumeNotRestarted"),
			action: resume,
		});
	});

	it("says only that it reconnects while it does, also for an exited session", () => {
		const reconnecting = { text: t("agents.chat.reconnecting") };
		expect(chatCardMessage({ ...ready, reconnecting: true })).toEqual(reconnecting);
		expect(chatCardMessage({ ...exited, reconnecting: true })).toEqual(reconnecting);
	});

	it("offers to try a conversation that could not be loaded again, also between its own tries", () => {
		const action = {
			run: "retryConnection",
			label: t("common.retry"),
			pending: false,
		};
		expect(chatCardMessage({ phase: "error", reconnecting: false })).toEqual({
			text: t("agents.chat.loadFailed"),
			action,
		});
		expect(chatCardMessage({ phase: "error", reconnecting: true })).toEqual({
			text: t("agents.chat.reconnecting"),
			action,
		});
	});
});
