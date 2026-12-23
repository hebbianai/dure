// @vitest-environment jsdom
import { cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { FolderQuestion } from "@/lib/ipc/dureFolderQuestions";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { useFolderQuestions } from "./folderQuestions";

const feed = vi.hoisted(() => ({
	read: vi.fn<() => Promise<readonly unknown[]>>(async () => []),
	changed: undefined as (() => void) | undefined,
}));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	backendSupports: async () => true,
}));
vi.mock("@/lib/ipc/dureFolderQuestions", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureFolderQuestions")>()),
	readFolderQuestions: feed.read,
}));
vi.mock("@/lib/agents/backendProfileFeedWatch", () => ({
	installBackendProfileFeedWatch: ({ apply }: { apply(): void }) => {
		feed.changed = apply;
		return () => {};
	},
}));

afterEach(cleanup);

it("has the starts under way read again whenever the questions change (#3460)", async () => {
	const told = vi.fn();
	const stop = useFailedStarts.subscribe(({ questions }, before) => {
		if (questions !== before.questions) told();
	});
	const { result } = renderHook(() => useFolderQuestions(true));
	await waitFor(() => expect(feed.changed).toBeDefined());
	const question = { operationId: "start-1" } as FolderQuestion;
	feed.read.mockResolvedValueOnce([question]);
	feed.changed?.();
	await waitFor(() => expect(result.current).toEqual([question]));
	expect(told).toHaveBeenCalledOnce();
	stop();
});
