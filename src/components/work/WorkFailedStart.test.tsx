// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { t } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import type { FailedStart } from "@/lib/work/failedStart";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { noChoices } from "@/lib/work/workSections";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const calls = vi.hoisted(() => ({ retry: vi.fn(), remove: vi.fn(), change: vi.fn(), toast: vi.fn(), answer: vi.fn() }));
vi.mock("@/lib/work/failedStart", () => ({ retryStart: calls.retry, removeStart: calls.remove }));
vi.mock("@/lib/agents/folderQuestions", async (original) => ({ ...(await original<object>()), answerFolderQuestion: calls.answer }));
vi.mock("@/lib/work/workListActions", () => ({ changeWorkRow: calls.change }));
vi.mock("@/lib/toast", () => ({ showErrorToast: calls.toast }));
vi.mock("@/lib/team/direct/appDirectConversations", () => {
	const state = { rows: [], sources: [] };
	return { directConversations: () => ({ subscribe: () => () => {}, getState: () => state }) };
});

import { FolderQuestionCorner } from "@/components/agents/FolderQuestionCard";
import { WorkFailedStart } from "@/components/work/WorkFailedStart";
import type { FolderQuestion } from "@/lib/ipc/dureFolderQuestions";
import { useFailedStarts } from "@/lib/work/failedStartStore";

const row = { key: "row", waits: true, direct: { conversation: "dm-a", source: { profile: "local" } } } as unknown as WorkRow;
const start = {
	agentId: "agent-a", name: "review", operationId: "start-a",
	authority: testDureBackendRouteAuthority("backend", "generation"),
	step: { stage: "structured_launch", errorCode: "host_failed", providerId: "claude" },
} as FailedStart;
const shows = () => render(<WorkFailedStart row={row} name="review" line={<p>agent line</p>} />);
const press = (key: string) => fireEvent.click(screen.getByRole("button", { name: t(key) }));
const question = () => screen.queryByRole("alertdialog", { name: t("work.failedStart.removeQuestion", { name: "review" }) });

beforeEach(() => useFailedStarts.setState({ ...useFailedStarts.getInitialState(), starts: new Map([["row", start]]) }, true));
afterEach(() => {
	cleanup();
	useWorkListChoices.setState(noChoices);
	for (const call of Object.values(calls)) call.mockReset();
});

describe("the line of a start that failed (#3532)", () => {
	it("says why in place of what the agent does", () => {
		shows();
		expect(screen.queryByText("agent line")).toBeNull();
		expect(screen.getByRole("status").textContent).toContain(t("agents.startFailure.chatHere", { provider: "Claude Code" }));
	});

	it("leaves every other conversation its line", () => {
		useFailedStarts.setState({ starts: new Map() });
		shows();
		expect(screen.getByText("agent line")).toBeTruthy();
	});

	it.each([
		["local", "work.new.folderWaits"],
		["server", "work.new.folderWaits"],
		["old-server", "agents.startFailure.folderWaiting"],
	])("says where a start on %s waits for the person's answer about its folder (#3460)", (profile, words) => {
		const servers = [
			{ id: "server", takesFolderAnswers: true },
			{ id: "old-server" },
		];
		useBackendCompatibilityStore.setState({ profiles: servers as never });
		useFailedStarts.setState({ starts: new Map(), waits: new Map([["row", start]]) });
		const there = { ...row, direct: { ...row.direct, source: { profile } } } as WorkRow;
		render(<WorkFailedStart row={there} name="review" line={<p>agent line</p>} />);
		expect(screen.getByRole("status").textContent).toBe(t(words));
		expect(screen.getByRole("status").dataset.tone).toBe("attention");
		expect(screen.queryByRole("button")).toBeNull();
		cleanup();
		render(<WorkFailedStart row={{ ...there, agent: {} } as WorkRow} name="review" line={<p>agent line</p>} />);
		expect(screen.getByText("agent line")).toBeTruthy();
	});

	it("asks a child's question about its folder under the bar, and in the corner again once it is left (#4086)", () => {
		const child = { key: "row", child: { agentId: "agent-a", name: "review", profile: "local" }, waits: true } as WorkRow;
		const asked = (agentId: string, at: number) =>
			({
				operationId: agentId, agentId, agentName: agentId, folder: "/work/" + agentId, provider: "codex",
				account: null, askedBy: null, schedule: null, askedAtMs: at, accountGone: false,
			}) satisfies FolderQuestion;
		const waiting = [asked("agent-a", 1), asked("agent-b", 2)];
		useFailedStarts.setState({ starts: new Map(), waits: new Map([["row", start]]) });
		const view = (open: boolean, hidden = false) => (
			<>
				<main>{open && <WorkFailedStart row={child} name="review" line={null} />}</main>
				<FolderQuestionCorner waiting={waiting} hidden={hidden} />
			</>
		);
		const folders = (within: Element) =>
			[...within.querySelectorAll('[data-slot="folder-question"] code')].map(({ textContent }) => textContent);
		const { container, rerender } = render(view(true));
		const main = container.querySelector("main") as HTMLElement;
		expect(folders(main)).toEqual(["/work/agent-a"]);
		expect(folders(container)).toEqual(["/work/agent-a", "/work/agent-b"]);
		// What outranks the corner doesn't cover the main area.
		rerender(view(true, true));
		expect(folders(container)).toEqual(["/work/agent-a"]);
		rerender(view(false));
		expect(folders(main)).toEqual([]);
		expect(folders(container)).toEqual(["/work/agent-a"]);
	});

	it("asks each open child's own question, and keeps an answer on its way when a card moves (#4086)", async () => {
		const child = (id: string) => ({ key: id, child: { agentId: id, name: id, profile: "local" }, waits: true }) as WorkRow;
		const asked = (agentId: string) =>
			({
				operationId: agentId, agentId, agentName: agentId, folder: "/work/" + agentId, provider: "codex",
				account: null, askedBy: null, schedule: null, askedAtMs: 1, accountGone: false,
			}) satisfies FolderQuestion;
		const waiting = [asked("agent-a"), asked("agent-b")];
		useFailedStarts.setState({ starts: new Map(), waits: new Map([["agent-a", start], ["agent-b", start]]) });
		const view = (open: string[]) => (
			<>
				{open.map((id) => <main key={id}><WorkFailedStart row={child(id)} name={id} line={null} /></main>)}
				<FolderQuestionCorner waiting={waiting} hidden={false} />
			</>
		);
		const { container, rerender } = render(view(["agent-a", "agent-b"]));
		const folders = () => [...container.querySelectorAll("main")].map((main) => main.querySelector("code")?.textContent);
		expect(folders()).toEqual(["/work/agent-a", "/work/agent-b"]);
		rerender(view(["agent-a"]));
		expect(folders()).toEqual(["/work/agent-a"]);

		let finish!: (outcome: unknown) => void;
		calls.answer.mockReturnValue(new Promise((resolve) => { finish = resolve; }));
		const buttons = () =>
			[...(container.querySelector('main [data-slot="folder-question"]') as HTMLElement).querySelectorAll("button")];
		await new Promise((resolve) => setTimeout(resolve, 600));
		fireEvent.click(buttons()[1] as HTMLElement);
		expect(calls.answer).toHaveBeenCalledOnce();
		rerender(view([]));
		rerender(view(["agent-a"]));
		expect(buttons().every(({ disabled }) => disabled)).toBe(true);
		await act(async () => finish({ kind: "other_app" }));
		expect(buttons().map(({ textContent }) => textContent)).toEqual([t("common.cancel"), t("agents.folderTrust.replace")]);
	});

	it("stacks a child's failure and its ways out, whatever the words are (#4086)", () => {
		const child = { key: "row", child: { agentId: "agent-a", name: "review", profile: "local" }, waits: true } as WorkRow;
		useFailedStarts.setState({ starts: new Map([["row", { ...start, onlyRemove: true }]]) });
		render(<WorkFailedStart row={child} name="review" line={null} />);
		const bar = screen.getByRole("status");
		expect(bar.dataset.tone).toBe("attention");
		expect(bar.textContent).toContain(t("agents.startFailure.chatHere", { provider: "Claude Code" }));
		expect(bar.contains(screen.getByRole("button", { name: t("common.remove") }))).toBe(false);
		press("common.remove");
		expect(question()).toBeTruthy();
	});

	it("shows nothing of it once the agent is listed", () => {
		render(<WorkFailedStart row={{ ...row, agent: {} } as WorkRow} name="review" line={<p>agent line</p>} />);
		expect(screen.getByText("agent line")).toBeTruthy();
	});

	it("offers only Remove for one that nothing can go on with", () => {
		useFailedStarts.setState({ starts: new Map([["row", { ...start, step: undefined, onlyRemove: true }]]) });
		shows();
		expect(screen.getByText(t("work.failedStart.onlyRemove"))).toBeTruthy();
		expect(screen.queryByRole("button", { name: t("common.retry") })).toBeNull();
		expect(screen.getByRole("button", { name: t("common.remove") })).toBeTruthy();
	});

	it("says that its folder wasn't trusted, and offers only Remove (#3460)", () => {
		useFailedStarts.setState({
			starts: new Map([["row", { ...start, step: undefined, onlyRemove: true, folderDeclined: true }]]),
		});
		const there = { ...row, direct: { ...row.direct, newest: { seq: 1 } } } as unknown as WorkRow;
		render(<WorkFailedStart row={there} name="review" line={null} />);
		const buttons = () => screen.queryAllByRole("button").map(({ textContent }) => textContent);
		expect(screen.getByText(t("agents.startFailure.folderNotTrusted"))).toBeTruthy();
		expect(buttons()).toEqual([t("common.remove")]);
		// Removed, its row is hidden, and the conversation still says why.
		act(() => useWorkListChoices.setState({ hidden: { row: JSON.stringify(["dm-a", 1]) } }));
		expect(screen.getByText(t("agents.startFailure.folderNotTrusted"))).toBeTruthy();
		expect(buttons()).toEqual([]);
	});

	it("tries again on the row's backend, once", async () => {
		calls.retry.mockReturnValue(new Promise(() => {}));
		shows();
		press("common.retry");
		press("common.retry");
		expect(calls.retry).toHaveBeenCalledExactlyOnceWith("local", start);
	});

	it("explains a refused retry even when the Run has no new step", async () => {
		const reasonCode = "permission_mode_unsupported";
		calls.retry.mockRejectedValue(Object.assign(new Error(reasonCode), {
			code: "agent_spawn_provider_preflight_failed", details: { reasonCode },
		}));
		shows();
		press("common.retry");
		await waitFor(() => expect(calls.toast).toHaveBeenCalledWith(t("agents.startFailure.permissionUnsupported")));
	});

	it("keeps a refused retry on its server even if the server list has gone away", async () => {
		const authority = testDureBackendRouteAuthority("backend", "generation", "server");
		useFailedStarts.setState({ starts: new Map([["row", { ...start, authority }]]) });
		calls.retry.mockRejectedValue({
			code: "agent_spawn_provider_unavailable", details: { reasonCode: "provider_executable_not_found" },
		});
		await useFailedStarts.getState().retry("row", "server");
		expect(calls.toast).toHaveBeenCalledWith(t("agents.startFailure.programMissingThere", { host: "backend.example.test" }));
	});

	it("asks before it removes, then hides the row", async () => {
		calls.remove.mockResolvedValue(undefined);
		shows();
		press("common.remove");
		expect(calls.remove).not.toHaveBeenCalled();
		press("common.cancel");
		expect(question()).toBeNull();
		press("common.remove");
		expect(question()).not.toBeNull();
		press("common.remove");
		await waitFor(() => expect(calls.change).toHaveBeenCalledExactlyOnceWith({ ...row, startWaits: false }, { operation: "hide" }));
		expect(useFailedStarts.getState().starts.size).toBe(0);
	});

	it("says so when the row of a removed one can't be hidden", async () => {
		calls.remove.mockResolvedValue(undefined);
		calls.change.mockRejectedValue(new Error("unsent words"));
		shows();
		press("common.remove");
		press("common.remove");
		await waitFor(() => expect(calls.toast).toHaveBeenCalledWith(t("work.row.saveFailed")));
	});

	it("keeps the row and says why when it can't be removed", async () => {
		calls.remove.mockRejectedValue(new Error("a session is there"));
		shows();
		press("common.remove");
		press("common.remove");
		await waitFor(() => expect(calls.toast).toHaveBeenCalledWith("a session is there"));
		expect(calls.change).not.toHaveBeenCalled();
		expect(useFailedStarts.getState().starts.get("row")).toBe(start);
	});
});
