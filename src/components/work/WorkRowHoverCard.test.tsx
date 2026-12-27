// @vitest-environment jsdom

import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { WorkRow } from "@/components/work/useWorkConversations";
import {
	WORK_ROW_HOVER_DELAY_MS,
	WorkRowHoverCard,
} from "@/components/work/WorkRowHoverCard";
import { publishConversationPlace } from "@/lib/agents/chat/conversationPresentationState";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import type { Project } from "@/types";

const project: Project = {
	id: "proj-dure",
	name: "dure",
	path: "/work/dure",
	kind: "local",
	isRepo: true,
	repositoryKey: "github.com/hebbianai/dure",
};

function makeRow(over: Partial<ReturnType<typeof agentFixture>> = {}): WorkRow {
	const app = agentFixture({
		id: "agent-hover-1",
		name: "remaining-issues",
		provider: "claude",
		projectId: project.id,
		branch: "feat/work-row-hover-card",
		...over,
	});
	return {
		key: `local\n${app.id}`,
		waits: false,
		agent: {
			id: app.id,
			profile: "local",
			managed: false,
			leads: false,
			needsPerson: false,
			session: "live",
			app,
		},
	};
}

function pointerMove(
	target: Element,
	options: { pointerType?: string; buttons?: number } = {},
) {
	const event = new Event("pointermove", { bubbles: true, cancelable: true });
	Object.assign(event, {
		pointerType: options.pointerType ?? "mouse",
		buttons: options.buttons ?? 0,
	});
	fireEvent(target, event);
}

const queryCard = () =>
	document.querySelector<HTMLElement>("[data-slot='work-row-hover-card']");

describe("WorkRowHoverCard", () => {
	beforeEach(() => {
		vi.useFakeTimers();
		useStore.setState({
			projects: [project],
			sshHosts: [],
			agentRuntimeLaunchPresentation: {
				"agent-hover-1": {
					ownerKey: "owner-1",
					routeAuthority: testDureBackendRouteAuthority("local", "gen-1"),
					selectionRevision: 1,
					launchSelection: {
						model: "claude-opus-4-6",
						effort: "high",
						permissionMode: "default",
					},
				},
			},
		});
	});

	afterEach(() => {
		publishConversationPlace("agent-hover-1", undefined);
		vi.useRealTimers();
		cleanup();
		useStore.setState({
			projects: [],
			sshHosts: [],
			agentRuntimeLaunchPresentation: {},
		});
	});

	it("opens after the hover delay with full title, repo, branch, environment, and model, and closes immediately on leave", async () => {
		const row = makeRow();
		const title = "Dure remaining issues resolution across worktrees";
		const { getByTestId } = render(
			<WorkRowHoverCard row={row} name={title}>
				<div data-testid="row">
					<button type="button">{title}</button>
				</div>
			</WorkRowHoverCard>,
		);

		pointerMove(getByTestId("row"));
		await act(() => vi.advanceTimersByTimeAsync(WORK_ROW_HOVER_DELAY_MS - 50));
		expect(queryCard()).toBeNull();

		await act(() => vi.advanceTimersByTimeAsync(50));
		const card = queryCard();
		expect(card).not.toBeNull();
		expect(card?.className).toContain("pointer-events-none");
		expect(
			card?.querySelector("[data-slot='work-row-hover-title']")?.textContent,
		).toBe(title);
		expect(
			card?.querySelector("[data-slot='work-row-hover-repo']")?.textContent,
		).toBe("hebbianai/dure");
		expect(
			card?.querySelector("[data-slot='work-row-hover-branch']")?.textContent,
		).toBe("feat/work-row-hover-card");
		expect(
			card?.querySelector("[data-slot='work-row-hover-env']")?.textContent,
		).toBe(t("common.backend.thisComputer"));
		expect(
			card?.querySelector("[data-slot='work-row-hover-provider']")?.textContent,
		).toBe("Claude Code · Opus 4.6");

		// Leaving the row dismisses the card immediately with zero close delay.
		fireEvent.pointerLeave(getByTestId("row"));
		expect(queryCard()).toBeNull();
	});

	it("names the agent's account by its label, where the row itself names none (#3901)", async () => {
		useStore.setState({
			accounts: [{ id: "acc-work", provider: "claude", name: "Work", dir: "/home/me/.dure/accounts/claude-work" }],
		});
		try {
			// The agent's login goes by its folder's name, as the CLI registers it.
			const row = makeRow({ credentialId: "claude-work" });
			const { getByTestId } = render(
				<WorkRowHoverCard row={row} name="Account task">
					<div data-testid="row">
						<button type="button">Account task</button>
					</div>
				</WorkRowHoverCard>,
			);
			pointerMove(getByTestId("row"));
			await act(() => vi.advanceTimersByTimeAsync(WORK_ROW_HOVER_DELAY_MS));
			expect(
				queryCard()?.querySelector("[data-slot='work-row-hover-account']")?.textContent,
			).toBe("Work");
		} finally {
			useStore.setState({ accounts: [] });
		}
	});

	it("shows the observed Cloud environment label for cloud chat sessions", async () => {
		publishConversationPlace("agent-hover-1", "cloud");
		const row = makeRow({ provider: "codex" });
		const { getByTestId } = render(
			<WorkRowHoverCard row={row} name="Cloud task">
				<div data-testid="row">
					<button type="button">Cloud task</button>
				</div>
			</WorkRowHoverCard>,
		);

		pointerMove(getByTestId("row"));
		await act(() => vi.advanceTimersByTimeAsync(WORK_ROW_HOVER_DELAY_MS));
		expect(
			queryCard()?.querySelector("[data-slot='work-row-hover-env']")?.textContent,
		).toBe("Codex Cloud");
	});

	it.each([
		"pointerdown",
		"contextmenu",
		"dragstart",
		"blur",
		"escape",
		"scroll",
	] as const)(
		"cancels a pending hover and closes an open card on %s",
		async (triggerEvent) => {
			const row = makeRow();
			const { getByTestId } = render(
				<div data-testid="scroller">
					<WorkRowHoverCard row={row} name="Long task title">
						<div data-testid="row">
							<button type="button">Long task title</button>
						</div>
					</WorkRowHoverCard>
				</div>,
			);

			const dispatch = () => {
				if (triggerEvent === "pointerdown")
					fireEvent.pointerDown(getByTestId("row"));
				else if (triggerEvent === "contextmenu")
					fireEvent.contextMenu(getByTestId("row"));
				else if (triggerEvent === "dragstart")
					fireEvent.dragStart(getByTestId("row"));
				else if (triggerEvent === "blur") fireEvent(window, new Event("blur"));
				else if (triggerEvent === "escape")
					fireEvent.keyDown(document, { key: "Escape" });
				else if (triggerEvent === "scroll")
					fireEvent.scroll(getByTestId("scroller"));
			};

			// Dismiss while timer is pending: card never opens.
			pointerMove(getByTestId("row"));
			await act(() => vi.advanceTimersByTimeAsync(WORK_ROW_HOVER_DELAY_MS / 2));
			dispatch();
			await act(() => vi.advanceTimersByTimeAsync(WORK_ROW_HOVER_DELAY_MS));
			expect(queryCard()).toBeNull();

			// Open, then dismiss: card closes immediately.
			pointerMove(getByTestId("row"));
			await act(() => vi.advanceTimersByTimeAsync(WORK_ROW_HOVER_DELAY_MS));
			expect(queryCard()).not.toBeNull();
			dispatch();
			expect(queryCard()).toBeNull();
		},
	);

	it("does not open on touch, during pointer drag, over nested tooltip buttons, or while context menu is open", async () => {
		const row = makeRow();
		const { getByTestId, rerender } = render(
			<div data-testid="menu-wrap">
				<WorkRowHoverCard row={row} name="Task">
					<div data-testid="row">
						<button type="button">Task</button>
						<button type="button" data-tooltip-trigger="" data-testid="resume">
							Resume
						</button>
					</div>
				</WorkRowHoverCard>
			</div>,
		);

		pointerMove(getByTestId("row"), { pointerType: "touch" });
		await act(() => vi.advanceTimersByTimeAsync(WORK_ROW_HOVER_DELAY_MS));
		expect(queryCard()).toBeNull();

		pointerMove(getByTestId("row"), { buttons: 1 });
		await act(() => vi.advanceTimersByTimeAsync(WORK_ROW_HOVER_DELAY_MS));
		expect(queryCard()).toBeNull();

		pointerMove(getByTestId("resume"));
		await act(() => vi.advanceTimersByTimeAsync(WORK_ROW_HOVER_DELAY_MS));
		expect(queryCard()).toBeNull();

		rerender(
			<div data-testid="menu-wrap" data-state="open">
				<WorkRowHoverCard row={row} name="Task">
					<div data-testid="row">
						<button type="button">Task</button>
					</div>
				</WorkRowHoverCard>
			</div>,
		);
		pointerMove(getByTestId("row"));
		await act(() => vi.advanceTimersByTimeAsync(WORK_ROW_HOVER_DELAY_MS));
		expect(queryCard()).toBeNull();
	});
});
