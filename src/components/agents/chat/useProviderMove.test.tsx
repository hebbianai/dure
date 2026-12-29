// @vitest-environment jsdom

import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { useProviderMoveLogins } from "@/components/agents/chat/useProviderMove";
import { agentFixture } from "@/test/agentFixtures";
import type { Provider } from "@/types";

const calls = vi.hoisted(() => ({
	moves: vi.fn(
		async (_profileId: string, _target: string, _terminal: boolean) => true,
	),
}));
vi.mock("@/lib/agents/providerMove", async (original) => ({
	...(await original<typeof import("@/lib/agents/providerMove")>()),
	backendMovesAgent: calls.moves,
}));

beforeEach(() => {
	calls.moves.mockClear();
});

const own = { inRecoveryGroup: () => false };
const offered = (provider: Provider) => {
	const chat = agentFixture({
		id: `agent-${provider}`,
		provider,
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId: "local",
			interactionSessionId: "chat-1",
		},
	});
	return renderHook(() =>
		useProviderMoveLogins(chat, {
			accounts: [],
			project: undefined,
			own,
			currentCredentialId: undefined,
			permissionMode: "default",
		}),
	).result;
};

it("offers a Codex Chat Claude Code only where its backend moves one there (#2857)", async () => {
	const moves = offered("codex");
	expect(moves.current.provider).toBeUndefined();
	await waitFor(() => expect(moves.current.provider).toBe("claude"));
	expect(calls.moves).toHaveBeenCalledExactlyOnceWith("local", "claude", false, false);

	calls.moves.mockResolvedValueOnce(false);
	const older = offered("codex");
	await act(async () => {});
	expect(calls.moves).toHaveBeenCalledTimes(2);
	expect(older.current.provider).toBeUndefined();
});

it("offers a Claude Chat Codex without asking its backend", () => {
	expect(offered("claude").current.provider).toBe("codex");
	expect(calls.moves).not.toHaveBeenCalled();
});
