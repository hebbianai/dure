// @vitest-environment jsdom
import { renderHook } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import type { FolderQuestion } from "@/lib/ipc/dureFolderQuestions";
import { useAnsweredDelegations } from "./answeredDelegations";

const resume = vi.hoisted(() => vi.fn(async () => {}));
vi.mock("@/lib/workflows/delegateOnceRuntime", () => ({
	resumeInterruptedDelegateOnceIntents: resume,
}));

const question = (operationId: string, server?: string): FolderQuestion => ({
	...(server ? { server } : {}),
	operationId,
	folder: "/work/folder",
	provider: "claude",
	account: null,
	agentName: "Fix the test",
	askedBy: null,
	schedule: null,
	askedAtMs: 1,
	accountGone: false,
});

it("sends a delegation again once its question is gone, and for nothing else", () => {
	const { rerender } = renderHook(({ waiting }) => useAnsweredDelegations(waiting), {
		initialProps: {
			waiting: [question("spawn-1"), question("dispatch.a"), question("dispatch.b", "server")],
		},
	});
	rerender({ waiting: [question("dispatch.a")] });
	expect(resume).not.toHaveBeenCalled();
	rerender({ waiting: [] });
	expect(resume).toHaveBeenCalledTimes(1);
	rerender({ waiting: [] });
	expect(resume).toHaveBeenCalledTimes(1);
});
