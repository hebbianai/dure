import { describe, expect, it, vi } from "vitest";
import type { NativeAgentRehostPresentationV1 } from "@/lib/agents/agentRehostSurface";
import {
	type AgentSessionRehostBackend,
	agentSessionRehostMirror,
	executeAgentSessionRehostStep,
	publishAgentSessionRehost,
} from "./agentSessionWindowRehost";

function createTestBackend(): {
	source: AgentSessionRehostBackend;
	large: AgentSessionRehostBackend;
} {
	const listeners = new Map<string, Set<(payload: unknown) => void>>();
	const make = (label: string): AgentSessionRehostBackend => ({
		currentWindowLabel: () => label,
		emitPresentation: async (target, payload) => {
			for (const listener of listeners.get(target) ?? []) listener(payload);
		},
		listenPresentation: async (listener) => {
			const set = listeners.get(label) ?? new Set();
			set.add(listener);
			listeners.set(label, set);
			return () => {
				set.delete(listener);
			};
		},
	});
	return { source: make("main"), large: make("win-session-agent-1") };
}

describe("agentSessionWindowRehost", () => {
	it("mirrors pre-update Host rehost state to the large window and forwards Update to the source pane", async () => {
		const { source, large } = createTestBackend();
		const run = vi.fn(async () => undefined);
		const first: NativeAgentRehostPresentationV1 = {
			refreshing: false,
			offerVersion: "0.3.2",
			rowText: null,
			refused: false,
		};
		const publication = publishAgentSessionRehost(
			"pane-1",
			{ presentation: first, run },
			source,
		);
		const mirror = agentSessionRehostMirror(
			{ sourceWindowLabel: "main", paneId: "pane-1" },
			(command) =>
				executeAgentSessionRehostStep({
					...command,
					panelId: "pane-1",
					replyWindowLabel: "win-session-agent-1",
				}),
			large,
		);
		const seen: (NativeAgentRehostPresentationV1 | null)[] = [];
		const unwatch = mirror.watch((presentation) => seen.push(presentation));
		try {
			await vi.waitFor(() => expect(seen[seen.length - 1]).toEqual(first));

			await mirror.run({ kind: "update" });
			expect(run).toHaveBeenCalledWith({ kind: "update" });

			const updating: NativeAgentRehostPresentationV1 = {
				refreshing: true,
				offerVersion: null,
				rowText: "Updating to 0.3.2",
				refused: false,
			};
			publication.update({ presentation: updating, run });
			await vi.waitFor(() => expect(seen[seen.length - 1]).toEqual(updating));
		} finally {
			unwatch();
			publication.dispose();
		}
	});
});
