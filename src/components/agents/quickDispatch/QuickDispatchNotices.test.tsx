// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
	beginQuickDispatchIntent,
	completeQuickDispatchIntent,
	failQuickDispatchIntent,
	type NewQuickDispatchIntent,
} from "@/lib/agents/quickDispatch/quickDispatchIntent";
import { SLOW_START_MS } from "@/lib/agents/quickDispatch/quickDispatchNotice";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";

import { QuickDispatchNotices } from "./QuickDispatchNotices";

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
const line = () => screen.queryAllByRole("status").map((node) => node.textContent);

beforeEach(() => {
	localStorage.clear();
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

	it("says why a start failed until it is closed or New agent has it", async () => {
		const { rerender } = render(<QuickDispatchNotices dialogOpen={false} />);
		const fail = async (message: string) => {
			const { intentId } = await beginQuickDispatchIntent(request());
			await failQuickDispatchIntent(intentId, { code: "agent_spawn_failed", message, atMs: Date.now() });
		};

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
});
