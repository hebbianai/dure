// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { FolderQuestion } from "@/lib/ipc/dureFolderQuestions";
import type { DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { answerFolderQuestion, useAskingServers, useFolderQuestions } from "./folderQuestions";

interface Watch {
	profiles(): ReadonlySet<string>;
	apply(profileId: string): void;
	opened(profileId: string): void;
	withdraw(profileId: string): void;
}
const feed = vi.hoisted(() => ({
	read: vi.fn<(server?: string) => Promise<readonly unknown[]>>(async () => []),
	give: vi.fn(async () => {}),
	watched: new Map<string, { opened(): void; changed(): void; lost(): void }>(),
}));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	backendSupports: async () => true,
}));
vi.mock("@/lib/ipc/dureFolderQuestions", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureFolderQuestions")>()),
	readFolderQuestions: feed.read,
	giveFolderTrust: feed.give,
}));
vi.mock("@/lib/agents/backendProfileFeedWatch", () => ({
	backendFeedRetryDelayMs: () => 1,
	installBackendProfileFeedWatch: ({ profiles, apply, opened, withdraw }: Watch) => {
		for (const id of profiles())
			feed.watched.set(id, {
				opened: () => opened(id),
				changed: () => apply(id),
				lost: () => withdraw(id),
			});
		return () => {
			for (const id of profiles()) {
				feed.watched.delete(id);
				withdraw(id);
			}
		};
	},
}));

afterEach(cleanup);

it("has the starts under way read again whenever the questions change (#3460)", async () => {
	const told = vi.fn();
	const stop = useFailedStarts.subscribe(({ questions }, before) => {
		if (questions !== before.questions) told();
	});
	const { result } = renderHook(() => useFolderQuestions(true));
	await waitFor(() => expect(feed.watched.has("local")).toBe(true));
	const question = { operationId: "start-1" } as FolderQuestion;
	feed.read.mockResolvedValueOnce([question]);
	feed.watched.get("local")?.changed();
	await waitFor(() => expect(result.current).toEqual([question]));
	expect(told).toHaveBeenCalledOnce();
	stop();
});

it("asks about a server's folders too, oldest first, until the server is out of reach (#3460)", async () => {
	const profiles = [
		{ id: "local", kind: "local" },
		{ id: "build-box", kind: "ssh" },
	] as DureBackendProfileSummary[];
	useBackendCompatibilityStore.setState({ profiles });
	const here = { operationId: "start-1", askedAtMs: 5 } as FolderQuestion;
	const there = { operationId: "start-2", askedAtMs: 4, server: "build-box" } as FolderQuestion;
	feed.read.mockImplementation(async (server) => (server ? [there] : [here]));
	const { result } = renderHook(() => useFolderQuestions(true));
	await waitFor(() => expect(feed.watched.size).toBe(2));
	for (const { changed } of feed.watched.values()) changed();
	await waitFor(() => expect(result.current).toEqual([there, here]));
	// The starts there wait all the same when a read fails: it is tried again.
	const quiet = vi.spyOn(console, "error").mockImplementation(() => {});
	feed.read.mockRejectedValueOnce(new Error("busy")).mockResolvedValueOnce([]);
	feed.watched.get("build-box")?.changed();
	await waitFor(() => expect(result.current).toEqual([here]));
	quiet.mockRestore();
	feed.watched.get("build-box")?.changed();
	await waitFor(() => expect(result.current).toEqual([there, here]));
	// A read that was under way when the link went tells nothing.
	feed.watched.get("build-box")?.changed();
	await act(async () => feed.watched.get("build-box")?.lost());
	expect(result.current).toEqual([here]);
	act(() => useBackendCompatibilityStore.setState({ profiles: [] }));
	expect([...feed.watched.keys()]).toEqual(["local"]);
});

it("knows the servers that hear this app, from when the feed opens until it is lost (#4448)", async () => {
	const profiles = [{ id: "build-box", kind: "ssh" }] as DureBackendProfileSummary[];
	useBackendCompatibilityStore.setState({ profiles });
	feed.read.mockResolvedValue([]);
	const { unmount } = renderHook(() => useFolderQuestions(true));
	await waitFor(() => expect(feed.watched.size).toBe(2));
	const asking = () => [...useAskingServers.getState().servers];
	expect(asking()).toEqual([]);
	await act(async () => {
		for (const { opened } of feed.watched.values()) opened();
	});
	// This computer is no server.
	expect(asking()).toEqual(["build-box"]);
	await act(async () => feed.watched.get("build-box")?.lost());
	expect(asking()).toEqual([]);
	await act(async () => feed.watched.get("build-box")?.opened());
	unmount();
	expect(asking()).toEqual([]);
});

it("shows the question as it is now when an answer is refused (#4425)", async () => {
	const shared = { operationId: "start-1", provider: "codex", account: null } as FolderQuestion;
	const named = { ...shared, account: "codex-work" } as FolderQuestion;
	feed.read.mockReset().mockResolvedValue([shared]);
	const { result } = renderHook(() => useFolderQuestions(true));
	await waitFor(() => expect(feed.watched.has("local")).toBe(true));
	feed.watched.get("local")?.opened();
	await waitFor(() => expect(result.current).toEqual([shared]));
	feed.read.mockResolvedValue([named]);
	feed.give.mockRejectedValueOnce(new Error("no agent waits for this"));
	await act(async () => {
		await expect(answerFolderQuestion(shared, true, [shared])).rejects.toThrow("no agent waits");
	});
	await waitFor(() => expect(result.current).toEqual([named]));
	expect(feed.give).toHaveBeenCalledOnce();
});
