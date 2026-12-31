// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setLang, t } from "@/lib/i18n";
import { queueItemKey, type QueuedWorkEntry } from "@/lib/work/workStartQueue";
import { WorkWaitingQueueBand } from "./WorkWaitingQueueBand";

const nowMs = new Date(2026, 6, 15, 14, 0).getTime();

function makeEntry(
	queueId: string,
	position: number,
	waitReason: QueuedWorkEntry["item"]["waitReason"],
	canStartNow: boolean,
): QueuedWorkEntry {
	return {
		key: queueItemKey("local", queueId),
		profileId: "local",
		item: {
			queueId,
			idempotencyKey: `key-${queueId}`,
			position,
			title: `Task ${position}`,
			projectName: "dure",
			providerId: "claude",
			accountName: "Work",
			model: null,
			effort: null,
			permissionMode: null,
			notePreview: "Run checks",
			createdAtMs: nowMs - 60_000,
			updatedAtMs: nowMs - 60_000,
			waitReason,
			canStartNow,
			unreadable: false,
		},
	};
}

beforeEach(() => {
	setLang("en");
});

afterEach(() => {
	cleanup();
});

describe("WorkWaitingQueueBand", () => {
	it("renders collapsible header, untruncated reason lines, hover/selection-only actions, and disables Start now at usage limit", async () => {
		const entries = [
			makeEntry(
				"q-1",
				1,
				{
					kind: "computer_busy",
					workingAgents: 4,
					maxWorking: 4,
					loadCritical: false,
					memoryCritical: false,
				},
				true,
			),
			makeEntry(
				"q-2",
				2,
				{
					kind: "usage_limit",
					providerId: "claude",
					accountName: "Work",
					resetsAtMs: new Date(2026, 6, 15, 16, 30).getTime(),
					fromLaunch: false,
				},
				false,
			),
		];
		const onToggleCollapsed = vi.fn();
		const onSelect = vi.fn();
		const onStartNow = vi.fn().mockResolvedValue(true);
		const onMoveUp = vi.fn().mockResolvedValue(true);
		const onRemove = vi.fn().mockResolvedValue(true);

		const { container } = render(
			<WorkWaitingQueueBand
				entries={entries}
				selectedKey={entries[0].key}
				collapsed={false}
				nowMs={nowMs}
				lang="en"
				onToggleCollapsed={onToggleCollapsed}
				onSelect={onSelect}
				onStartNow={onStartNow}
				onMoveUp={onMoveUp}
				onRemove={onRemove}
			/>,
		);

		// Header displays label and count and toggles collapse.
		const toggle = container.querySelector(
			'[data-slot="work-waiting-queue-band"] button[aria-expanded]',
		) as HTMLButtonElement;
		expect(toggle).toBeTruthy();
		expect(toggle.getAttribute("aria-expanded")).toBe("true");
		expect(toggle.textContent).toContain(t("work.queue.bandTitle"));
		expect(toggle.textContent).toContain("2");
		fireEvent.click(toggle);
		expect(onToggleCollapsed).toHaveBeenCalledTimes(1);

		// Reason lines never truncate or line-clamp.
		const reasons = container.querySelectorAll('[data-slot="work-queue-row-reason"]');
		expect(reasons).toHaveLength(2);
		expect(reasons[0].textContent).toBe(
			"Waits for room on this computer (4 of 4 working). Press Start now, or raise the limit in Settings › Agents.",
		);
		for (const reason of reasons) {
			expect(reason.className).not.toContain("truncate");
			expect(reason.className).not.toContain("line-clamp");
		}

		// Selected row shows actions; unselected row hides actions until hover/focus.
		const actionBars = container.querySelectorAll(
			'[data-slot="work-queue-row-actions"]',
		);
		expect(actionBars[0].className).toContain("opacity-100");
		expect(actionBars[1].className).toContain("opacity-0");
		expect(actionBars[1].className).toContain("group-hover/queue-row:opacity-100");
		expect(actionBars[1].className).toContain(
			"group-focus-within/queue-row:opacity-100",
		);

		// Start now enabled for computer_busy (#1) and disabled for usage_limit (#2).
		const startButtons = screen.getAllByRole("button", {
			name: t("work.queue.action.startNow"),
		});
		expect(
			(startButtons[0] as HTMLButtonElement).disabled ||
				startButtons[0].getAttribute("aria-disabled") === "true",
		).toBe(false);
		expect(
			(startButtons[1] as HTMLButtonElement).disabled ||
				startButtons[1].getAttribute("aria-disabled") === "true",
		).toBe(true);

		// Move up appears only for #2, not #1.
		const moveUpButtons = screen.getAllByRole("button", {
			name: t("work.queue.action.moveUp"),
		});
		expect(moveUpButtons).toHaveLength(1);

		fireEvent.click(startButtons[0]);
		await waitFor(() => expect(onStartNow).toHaveBeenCalledWith(entries[0]));

		fireEvent.click(moveUpButtons[0]);
		await waitFor(() => expect(onMoveUp).toHaveBeenCalledWith(entries[1]));

		const takeOutButtons = screen.getAllByRole("button", {
			name: t("work.queue.action.takeOut"),
		});
		await waitFor(() => {
			expect(
				(takeOutButtons[1] as HTMLButtonElement).disabled ||
					takeOutButtons[1].getAttribute("aria-disabled") === "true",
			).toBe(false);
		});
		fireEvent.click(takeOutButtons[1]);
		await waitFor(() => expect(onRemove).toHaveBeenCalledWith(entries[1]));
	});

	it("hides rows when collapsed", () => {
		const entry = makeEntry("q-1", 1, null, true);
		render(
			<WorkWaitingQueueBand
				entries={[entry]}
				selectedKey={null}
				collapsed={true}
				nowMs={nowMs}
				lang="en"
				onToggleCollapsed={vi.fn()}
			/>,
		);
		expect(screen.queryByText("Task 1")).toBeNull();
	});

	it("groups rows by place with local first and quiet server sub-headings only when multiple places wait", () => {
		const localOne = makeEntry("q-local-1", 1, null, true);
		const localTwo = makeEntry("q-local-2", 2, null, true);
		const remoteOne: QueuedWorkEntry = {
			...makeEntry("q-remote-1", 1, null, true),
			key: queueItemKey("ssh-build-box", "q-remote-1"),
			profileId: "ssh-build-box",
			item: {
				...makeEntry("q-remote-1", 1, null, true).item,
				title: "Remote build",
			},
		};
		const serverNameOf = (entry: QueuedWorkEntry) =>
			entry.profileId === "ssh-build-box" ? "build-box" : null;

		const { container, rerender } = render(
			<WorkWaitingQueueBand
				entries={[localOne, localTwo]}
				selectedKey={null}
				collapsed={false}
				nowMs={nowMs}
				lang="en"
				serverNameOf={serverNameOf}
				onToggleCollapsed={vi.fn()}
			/>,
		);
		expect(
			container.querySelectorAll('[data-slot="work-queue-place-heading"]'),
		).toHaveLength(0);

		rerender(
			<WorkWaitingQueueBand
				entries={[remoteOne, localOne, localTwo]}
				selectedKey={null}
				collapsed={false}
				nowMs={nowMs}
				lang="en"
				serverNameOf={serverNameOf}
				onToggleCollapsed={vi.fn()}
			/>,
		);
		const headings = container.querySelectorAll(
			'[data-slot="work-queue-place-heading"]',
		);
		expect(headings).toHaveLength(1);
		expect(headings[0].textContent).toBe("build-box");

		const groups = container.querySelectorAll(
			'[data-slot="work-queue-place-group"]',
		);
		expect(groups).toHaveLength(2);
		expect(groups[0].textContent).toContain("Task 1");
		expect(groups[0].textContent).toContain("Task 2");
		expect(groups[0].textContent).not.toContain("build-box");
		expect(groups[1].textContent).toContain("build-box");
		expect(groups[1].textContent).toContain("Remote build");
	});

	it("renders failed Undo/replacement pending restores even when no queued entries remain", async () => {
		const onRetryRestore = vi.fn().mockResolvedValue(true);
		const onDiscardRestore = vi.fn();
		const { container } = render(
			<WorkWaitingQueueBand
				entries={[]}
				pendingRestores={[
					{
						id: "undo-key-1",
						profileId: "local",
						title: "Keep my prompt safe",
						previousPosition: 1,
						restore: {
							start: {
								schemaVersion: 1,
								idempotencyKey: "old-key",
								note: "Keep my prompt safe",
								place: { kind: "no_project" },
								providerId: "claude",
							},
							permissionInherited: true,
							source: "desktop_or_cli",
							notify: null,
							noRecovery: false,
							ephemeral: false,
						},
						patch: { kind: "undo" },
						error: "Backend unreachable",
					},
				]}
				selectedKey={null}
				collapsed={false}
				nowMs={nowMs}
				lang="en"
				onToggleCollapsed={vi.fn()}
				onRetryRestore={onRetryRestore}
				onDiscardRestore={onDiscardRestore}
			/>,
		);
		expect(screen.getByText("Keep my prompt safe")).toBeTruthy();
		expect(container.textContent).toContain("Backend unreachable");

		fireEvent.click(screen.getByRole("button", { name: t("common.retry") }));
		await waitFor(() =>
			expect(onRetryRestore).toHaveBeenCalledWith("undo-key-1"),
		);

		fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
		expect(onDiscardRestore).toHaveBeenCalledWith("undo-key-1");
	});
});
