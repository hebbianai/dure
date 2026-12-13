import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { installAgentAttentionWatch } from "@/lib/agents/agentAttentionWatch";
import type { DureAgentActivityV1 } from "@/lib/ipc/dureAgentActivity";
import { useStore } from "@/store";
import type { Agent } from "@/types";

// The backend's own watch tells the same events while it runs, and a phone is
// told an event id once: both sides read one table of ids.
const { chatEventIdsVersion, cases } = JSON.parse(
	readFileSync(
		fileURLToPath(
			new URL(
				"../../../crates/dure-app/phone-hub/testdata/chat-event-ids-v1.json",
				import.meta.url,
			),
		),
		"utf8",
	),
) as {
	chatEventIdsVersion: number;
	cases: {
		name: string;
		desktopSessionId: string;
		activity: DureAgentActivityV1;
		eventId: string | null;
	}[];
};

function chatAgent(activity: DureAgentActivityV1, sessionId: string): Agent {
	return {
		id: activity.agentId,
		name: "Chat",
		provider: "claude",
		projectId: "project-1",
		worktreePath: "/work",
		branch: "main",
		sessionId,
		sessionKind: "pty",
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId: "local",
			interactionSessionId: activity.interactionSessionId,
		},
	} as Agent;
}

describe("a chat agent's events on the desktop", () => {
	let stop = () => {};
	afterEach(() => {
		stop();
		useStore.setState({ agents: [], structuredAgentRuntimeTiers: {} });
		useAgentAttention.setState({ episodes: {}, episodeIds: {}, displayStates: {} });
	});

	it("reads this version of the table", () => {
		expect(chatEventIdsVersion).toBe(1);
	});

	it.each(cases)("$name", ({ activity, desktopSessionId, eventId }) => {
		const shows = (state: DureAgentActivityV1) =>
			useStore.setState({
				structuredAgentRuntimeTiers: { local: { [activity.agentId]: state } },
			});
		const before: DureAgentActivityV1 = {
			...activity,
			activity: "working",
			attention: "none",
			attentionId: undefined,
			turnCompletedSequence: "0",
		};
		useStore.setState({ agents: [chatAgent(activity, desktopSessionId)] });
		shows(before);
		stop = installAgentAttentionWatch();
		shows(activity);
		expect(useAgentAttention.getState().episodeIds[activity.agentId]).toBe(
			eventId ?? undefined,
		);
	});
});
