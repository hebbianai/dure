// @vitest-environment jsdom
import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ConversationContinuation } from "@/components/sessions/useConversationContinuation";
import { t } from "@/lib/i18n";
import { agentFixture } from "@/test/agentFixtures";

const mocks = vi.hoisted(() => ({
	continuation: { state: "none" } as ConversationContinuation,
	resume: vi.fn<() => Promise<unknown>>(),
	check: vi.fn(() => Promise.resolve()),
	worktree: vi.fn<() => Promise<string | undefined>>(),
	toast: vi.fn(),
}));
vi.mock("@/components/sessions/useConversationContinuation", () => ({
	useConversationContinuation: () => mocks.continuation,
}));
vi.mock("@/components/sessions/useEndedSessionRecovery", () => ({ resumeEndedAgent: mocks.resume }));
vi.mock("@/lib/sessions/recovery/conversationWriterCheck", () => ({ checkConversationWriter: mocks.check }));
vi.mock("@/lib/sessions/managed/agentWorktreeInspection", () => ({ inspectAgentWorktree: mocks.worktree }));
vi.mock("@/lib/toast", () => ({ showErrorToast: mocks.toast }));

import { useWorkResume } from "@/components/work/useWorkResume";

const agent = agentFixture({ id: "agent-1" });

beforeEach(() => {
	vi.clearAllMocks();
	mocks.continuation = { state: "none" };
	mocks.resume.mockResolvedValue(undefined);
	mocks.worktree.mockResolvedValue("present");
});

describe("Resume away from an agent's own view (#3407)", () => {
	it("is offered as the end bar offers it: not while its conversation is held, goes on elsewhere, or isn't known yet", () => {
		const offered = () => renderHook(() => useWorkResume(agent)).result.current.resume !== undefined;
		expect(offered()).toBe(true);
		expect(mocks.check).toHaveBeenCalledWith(agent);
		for (const continuation of [
			{ state: "checking" },
			{ state: "held" },
			{ state: "named", agentId: "agent-2", name: "next" },
			{ state: "certain", agentId: "agent-2", name: "next" },
		] as const) {
			mocks.continuation = continuation;
			expect(offered()).toBe(false);
		}
		expect(renderHook(() => useWorkResume(undefined)).result.current.resume).toBeUndefined();
	});

	it("runs the one Resume once at a time", async () => {
		let finish: () => void = () => {};
		mocks.resume.mockReturnValue(new Promise<void>((done) => { finish = done; }));
		const { result } = renderHook(() => useWorkResume(agent));
		await act(async () => result.current.resume?.());
		expect(result.current.resuming).toBe(true);
		await act(async () => result.current.resume?.());
		expect(mocks.resume).toHaveBeenCalledExactlyOnceWith(agent);
		await act(async () => finish());
		expect(result.current.resuming).toBe(false);
		expect(mocks.toast).not.toHaveBeenCalled();
	});

	it("leaves a gone worktree to the end bar, as the reboot recovery does", async () => {
		mocks.worktree.mockResolvedValue("missing");
		const { result } = renderHook(() => useWorkResume(agent));
		await act(async () => result.current.resume?.());
		expect(mocks.resume).not.toHaveBeenCalled();
		expect(mocks.toast).toHaveBeenCalledWith(
			t("agents.resume.worktreeMissing", { action: t("terminal.recovery.recreateWorktree") }),
		);
	});

	it("says why an SSH agent didn't start", async () => {
		const remote = agentFixture({
			id: "agent-1",
			runtimeBinding: {
				schemaVersion: 1,
				runtime: "hmux_managed_v1",
				source: "ssh",
				hostId: "host-1",
				sessionId: "session-1",
				workspaceId: "workspace-1",
				createIdempotencyKey: "create-1",
				commandBridgeNonce: "bridge-1",
			},
		});
		// A refused native command throws its text, not an Error.
		mocks.resume.mockRejectedValue("hmux_ssh_timed_out: no answer");
		const { result } = renderHook(() => useWorkResume(remote));
		await act(async () => result.current.resume?.());
		expect(mocks.toast).toHaveBeenCalledExactlyOnceWith(
			`${t("terminal.recovery.startFailed")} hmux_ssh_timed_out: no answer`,
		);
	});

	it("says a failure in the end bar's words, not the error's", async () => {
		mocks.resume.mockRejectedValue(new Error("managed exact resume launch target is unavailable"));
		const { result } = renderHook(() => useWorkResume(agent));
		await act(async () => result.current.resume?.());
		expect(mocks.toast).toHaveBeenCalledExactlyOnceWith(t("terminal.recovery.resumeFailed"));
		expect(result.current.resuming).toBe(false);
	});
});
