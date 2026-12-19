// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
	beginQuickDispatchIntent,
	completeQuickDispatchIntent,
	failQuickDispatchIntent,
	type NewQuickDispatchIntent,
	reopenQuickDispatchIntent,
} from "@/lib/agents/quickDispatch/quickDispatchIntent";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";

import { WorkStarts } from "@/components/work/WorkStarts";
import { useWorkStarts } from "@/components/work/useWorkStarts";

import { QuickDispatchNotices } from "./QuickDispatchNotices";

const mocks = vi.hoisted(() => ({
	downloads: new Map<string, { receivedBytes: number; totalBytes?: number } | null>(),
}));
vi.mock("@/lib/agents/quickDispatch/startWait", async (original) => ({
	...(await original<object>()),
	useStartDownloads: () => mocks.downloads,
}));

const HOST = "build-box-with-a-rather-long-name.example.internal";
const request = (over: Partial<NewQuickDispatchIntent> = {}): NewQuickDispatchIntent => ({
	promptText: "Say hello",
	attachmentPaths: [],
	projectId: "p1",
	providerId: "claude",
	accountId: null,
	model: null,
	effort: null,
	typedName: null,
	useWorktree: false,
	...over,
});
const remoteTarget = { hostId: "h1", path: "/srv/app", host: "10.0.0.1", port: 22, user: "dev", registrationGeneration: null, sshConfigAlias: null };
const SLOW_START_MS = 10_000;
const line = () => screen.queryAllByRole("status").map((node) => node.textContent);

beforeEach(() => {
	localStorage.clear();
	mocks.downloads.clear();
	useStore.setState({
		sshHosts: [{ id: "h1", name: HOST, host: "10.0.0.1", port: 22, user: "dev", auth: "auto" }],
	});
});
afterEach(() => {
	cleanup();
	vi.useRealTimers();
});

describe("QuickDispatchNotices", () => {
	it("stands from the request until the agent is there", async () => {
		render(<QuickDispatchNotices dialogOpen={false} />);
		expect(line()).toEqual([]);

		const intent = await act(() => beginQuickDispatchIntent(request()));
		expect(line()).toEqual([t("agents.quickDispatch.progress.starting")]);

		await act(() => completeQuickDispatchIntent(intent.intentId));
		expect(line()).toEqual([]);
	});

	it("is there after a reload, and when another window starts an agent", async () => {
		await beginQuickDispatchIntent(request({ useWorktree: true }));
		render(<QuickDispatchNotices dialogOpen={false} />);
		expect(line()).toEqual([t("agents.quickDispatch.progress.spawning")]);

		// Another window's write reaches this one as a storage event alone.
		act(() => {
			localStorage.clear();
			window.dispatchEvent(new StorageEvent("storage", { key: null }));
		});
		expect(line()).toEqual([]);
	});

	it("grows by what a first Claude chat downloads, with the server's whole name", async () => {
		const started = t("agents.quickDispatch.progress.startingOn", { host: HOST });
		render(<QuickDispatchNotices dialogOpen={false} />);
		vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
		await act(() => beginQuickDispatchIntent(request({ remoteTarget })));

		act(() => vi.advanceTimersByTime(SLOW_START_MS - 100));
		expect(line()).toEqual([started]);
		act(() => vi.advanceTimersByTime(200));
		expect(line()).toEqual([`${started}${t("agents.quickDispatch.progress.firstClaudeChatThere")}`]);
	});

	it("is one line for several starts", async () => {
		render(<QuickDispatchNotices dialogOpen={false} />);
		for (const projectId of ["p1", "p2", "p3"]) await act(() => beginQuickDispatchIntent(request({ projectId })));

		expect(line()).toEqual([t("agents.quickDispatch.progress.startingMany", { count: 3 })]);
	});

	it("stays closed for a start that was closed, but not for the next one or for its failure", async () => {
		render(<QuickDispatchNotices dialogOpen={false} />);
		const first = await act(() => beginQuickDispatchIntent(request()));
		fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
		expect(line()).toEqual([]);

		const second = await act(() => beginQuickDispatchIntent(request()));
		expect(line()).toEqual([t("agents.quickDispatch.progress.starting")]);
		await act(() => completeQuickDispatchIntent(second.intentId));
		expect(line()).toEqual([]);

		await act(() =>
			failQuickDispatchIntent(first.intentId, { code: "agent_spawn_failed", message: "It is gone.", atMs: Date.now() }),
		);
		expect(line()[0]).toContain("It is gone.");
	});

	const fail = async (message: string, intentId?: string) => {
		const id = intentId ?? (await beginQuickDispatchIntent(request())).intentId;
		await failQuickDispatchIntent(id, { code: "agent_spawn_failed", message, atMs: Date.now() });
		return id;
	};

	it("says what the start downloads, with numbers that only the eye follows", async () => {
		const { intentId } = await beginQuickDispatchIntent(request({ remoteTarget }));
		mocks.downloads.set(intentId, { receivedBytes: 120.4 * 1024 ** 2, totalBytes: 291.2 * 1024 ** 2 });
		const { rerender } = render(<QuickDispatchNotices dialogOpen={false} />);
		const says = `${t("agents.quickDispatch.progress.startingOn", { host: HOST })}${t("agents.quickDispatch.progress.downloadingClaude")}`;
		const numbers = t("agents.quickDispatch.progress.downloaded", { received: 120, total: 291 });
		expect(line()).toEqual([says + numbers]);
		expect(screen.getByText(numbers).closest("[aria-hidden]")).toBeTruthy();

		mocks.downloads.set(intentId, { receivedBytes: 5 });
		rerender(<QuickDispatchNotices dialogOpen={false} />);
		expect(line()).toEqual([says]);

		// What may be downloaded is no longer said once it was.
		mocks.downloads.set(intentId, null);
		rerender(<QuickDispatchNotices dialogOpen={false} />);
		expect(line()).toEqual([t("agents.quickDispatch.progress.startingOn", { host: HOST })]);

	});

	it("loses nothing when it is closed: the list has the numbers too", async () => {
		const { intentId } = await beginQuickDispatchIntent(request());
		mocks.downloads.set(intentId, { receivedBytes: 10 * 1024 ** 2, totalBytes: 291 * 1024 ** 2 });
		const List = () => <WorkStarts starts={useWorkStarts()} />;
		const { container } = render(
			<>
				<QuickDispatchNotices dialogOpen={false} />
				<List />
			</>,
		);
		fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
		expect(line()).toEqual([]);

		const numbers = t("agents.quickDispatch.progress.downloaded", { received: 10, total: 291 });
		expect(container.querySelector("p")?.textContent).toBe(
			`${t("work.list.starting")} ${t("agents.quickDispatch.progress.downloadingClaude")}${numbers}`,
		);
		expect(screen.getByText(numbers).closest("[aria-hidden]")?.className).toContain("tabular-nums");
	});

	it("says the download of several starts when they wait for the same one", async () => {
		const many = (count: number) => t("agents.quickDispatch.progress.startingMany", { count });
		const download = { receivedBytes: 120 * 1024 ** 2, totalBytes: 291 * 1024 ** 2 };
		for (let start = 0; start < 2; start++) {
			mocks.downloads.set((await beginQuickDispatchIntent(request({ remoteTarget }))).intentId, download);
		}
		const { rerender } = render(<QuickDispatchNotices dialogOpen={false} />);
		expect(line()).toEqual([
			`${many(2)}${t("agents.quickDispatch.progress.downloadingClaude")}${t("agents.quickDispatch.progress.downloaded", { received: 120, total: 291 })}`,
		]);

		// One on another computer waits for a download of its own.
		const here = await act(() => beginQuickDispatchIntent(request()));
		mocks.downloads.set(here.intentId, download);
		rerender(<QuickDispatchNotices dialogOpen={false} />);
		expect(line()).toEqual([many(3)]);
	});

	it("shows a start that another window wrote, and takes no notice of other keys", async () => {
		const KEY = "dure:quick-dispatch-intents:v1";
		await beginQuickDispatchIntent(request());
		const written = localStorage.getItem(KEY) as string;
		localStorage.removeItem(KEY);
		render(<QuickDispatchNotices dialogOpen={false} />);
		const storage = (key: string) => act(() => void window.dispatchEvent(new StorageEvent("storage", { key })));

		localStorage.setItem(KEY, written);
		storage("something-else");
		expect(line()).toEqual([]);
		storage(KEY);
		expect(line()).toEqual([t("agents.quickDispatch.progress.starting")]);
	});

	it("says why a start failed until it is closed or New agent has it", async () => {
		const { rerender } = render(<QuickDispatchNotices dialogOpen={false} />);

		await act(() => fail("The server is gone."));
		expect(line()[0]).toContain("The server is gone.");
		expect(line()[0]).toContain(t("agents.quickDispatch.failedRetryHint"));
		fireEvent.click(screen.getByRole("button", { name: t("agents.quickDispatch.dismissFailure") }));
		expect(line()).toEqual([]);

		await act(() => fail("Once more."));
		expect(line()[0]).toContain("Once more.");
		rerender(<QuickDispatchNotices dialogOpen />);
		rerender(<QuickDispatchNotices dialogOpen={false} />);
		expect(line()).toEqual([]);
	});

	it("keeps a failure that comes while New agent is open", async () => {
		const { rerender } = render(<QuickDispatchNotices dialogOpen />);
		await act(() => fail("It came late."));
		rerender(<QuickDispatchNotices dialogOpen={false} />);
		expect(line()[0]).toContain("It came late.");
	});

	it("stands again for a start that is tried again, and says when that fails too", async () => {
		const { rerender } = render(<QuickDispatchNotices dialogOpen={false} />);
		vi.useFakeTimers({ toFake: ["Date"] });
		const id = await act(() => fail("First."));
		rerender(<QuickDispatchNotices dialogOpen />);
		vi.advanceTimersByTime(60_000);

		await act(() => reopenQuickDispatchIntent(id));
		rerender(<QuickDispatchNotices dialogOpen={false} />);
		// A start of its own: what takes long isn't said at once.
		expect(line()).toEqual([t("agents.quickDispatch.progress.starting")]);

		await act(() => fail("Second.", id));
		expect(line()[0]).toContain("Second.");
	});
});
