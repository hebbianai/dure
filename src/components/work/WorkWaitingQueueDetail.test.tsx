// @vitest-environment jsdom
import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setLang, t } from "@/lib/i18n";
import type { QueuedStartDetail } from "@/lib/ipc/dureAgentStartQueue";
import { dayAndClockIn } from "@/lib/ui/clockMoment";
import { queueItemKey, type QueuedWorkEntry } from "@/lib/work/workStartQueue";

vi.mock("@/lib/agents/backendLoginRegistry", () => ({
	useBackendLogins: () => ({ registry: undefined }),
}));
vi.mock("@/components/agents/useProviderCatalog", () => ({
	useProviderCatalog: () => ({
		catalog: {
			models: [
				{
					value: "sonnet",
					displayName: "Sonnet",
					supportsEffort: true,
					supportedEffortLevels: ["medium", "high"],
				},
			],
		},
	}),
}));

import { WorkWaitingQueueDetail } from "./WorkWaitingQueueDetail";

const nowMs = new Date(2026, 6, 15, 14, 30).getTime();
const createdMs = new Date(2026, 6, 15, 14, 12).getTime();

function makeDetail(
	overrides: Partial<QueuedStartDetail> = {},
): QueuedStartDetail {
	return {
		queueId: "queue-1",
		idempotencyKey: "key-1",
		position: 2,
		title: "Audit API error paths",
		projectName: "dure",
		providerId: "claude",
		accountName: "Work",
		model: "sonnet",
		effort: "high",
		permissionMode: "require_approvals",
		notePreview: "Inspect every error path.",
		note: "Inspect every error path and add tests for edge cases.",
		createdAtMs: createdMs,
		updatedAtMs: createdMs,
		waitReason: {
			kind: "computer_busy",
			workingAgents: 4,
			maxWorking: 4,
			loadCritical: false,
			memoryCritical: false,
		},
		canStartNow: true,
		unreadable: false,
		restore: {
			start: {
				schemaVersion: 1,
				idempotencyKey: "key-1",
				note: "Inspect every error path and add tests for edge cases.",
				place: { kind: "no_project" },
				providerId: "claude",
			},
			permissionInherited: true,
			source: "desktop_or_cli",
			notify: null,
			noRecovery: false,
			ephemeral: false,
		},
		...overrides,
	};
}

function entryOf(detail: QueuedStartDetail): QueuedWorkEntry {
	return {
		key: queueItemKey("local", detail.queueId),
		profileId: "local",
		item: detail,
	};
}

beforeEach(() => {
	setLang("en");
});

afterEach(() => {
	cleanup();
});

describe("WorkWaitingQueueDetail", () => {
	it("shows '#N in line · Added <time>' with no Waiting chip and untruncated reason line", () => {
		const detail = makeDetail();
		const { container } = render(
			<WorkWaitingQueueDetail
				entry={entryOf(detail)}
				initialDetail={detail}
				nowMs={nowMs}
			/>,
		);

		const meta = container.querySelector('[data-slot="work-queue-detail-meta"]');
		expect(meta?.textContent).toBe(
			`#2 in line · Added ${dayAndClockIn("en", createdMs, nowMs)}`,
		);
		expect(screen.queryByText(/^Waiting$/)).toBeNull();

		const reason = container.querySelector(
			'[data-slot="work-queue-detail-reason"]',
		);
		expect(reason?.className).not.toContain("truncate");
		expect(reason?.className).not.toContain("line-clamp");
		expect(reason?.textContent).toBe(
			"Waits for room on this computer (4 of 4 working). Press Start now, or raise the limit in Settings › Agents.",
		);

		const startNow = screen.getByRole("button", {
			name: t("work.queue.action.startNow"),
		}) as HTMLButtonElement;
		expect(startNow.disabled).toBe(false);
		expect(screen.getByText(detail.note)).toBeTruthy();
	});

	it("disables Start now when waiting for a login usage limit", () => {
		const detail = makeDetail({
			position: 1,
			waitReason: {
				kind: "usage_limit",
				providerId: "claude",
				accountName: "Work",
				resetsAtMs: new Date(2026, 6, 15, 16, 0).getTime(),
				fromLaunch: false,
			},
			canStartNow: false,
		});
		render(
			<WorkWaitingQueueDetail
				entry={entryOf(detail)}
				initialDetail={detail}
				nowMs={nowMs}
			/>,
		);
		const startNow = screen.getByRole("button", {
			name: t("work.queue.action.startNow"),
		}) as HTMLButtonElement;
		expect(startNow.disabled).toBe(true);
	});

	it("offers Choose account…, Choose model…, and Choose permission… recovery for removed fields", async () => {
		const onReplaceField = vi.fn().mockResolvedValue("queue-new");

		const removedAccount = makeDetail({
			waitReason: {
				kind: "account_removed",
				providerId: "claude",
				accountName: "Old Work",
				fromLaunch: false,
			},
			canStartNow: false,
		});
		const { rerender } = render(
			<WorkWaitingQueueDetail
				entry={entryOf(removedAccount)}
				initialDetail={removedAccount}
				nowMs={nowMs}
				onReplaceField={onReplaceField}
			/>,
		);
		expect(
			screen.getByRole("button", {
				name: t("work.queue.recovery.chooseAccount"),
			}),
		).toBeTruthy();
		expect(
			(
				screen.getByRole("button", {
					name: t("work.queue.action.startNow"),
				}) as HTMLButtonElement
			).disabled,
		).toBe(true);

		const removedModel = makeDetail({
			waitReason: {
				kind: "model_unavailable",
				providerId: "claude",
				model: "deprecated-model",
				fromLaunch: false,
			},
			canStartNow: false,
		});
		rerender(
			<WorkWaitingQueueDetail
				entry={entryOf(removedModel)}
				initialDetail={removedModel}
				nowMs={nowMs}
				onReplaceField={onReplaceField}
			/>,
		);
		expect(
			screen.getByRole("button", {
				name: t("work.queue.recovery.chooseModel"),
			}),
		).toBeTruthy();

		const removedPermission = makeDetail({
			waitReason: {
				kind: "permission_removed",
				providerId: "claude",
			},
			canStartNow: false,
		});
		rerender(
			<WorkWaitingQueueDetail
				entry={entryOf(removedPermission)}
				initialDetail={removedPermission}
				nowMs={nowMs}
				onReplaceField={onReplaceField}
			/>,
		);
		expect(
			screen.getByRole("button", {
				name: t("work.queue.recovery.choosePermission"),
			}),
		).toBeTruthy();
	});

	it("invokes reorder and take-out callbacks from detail actions", async () => {
		const detail = makeDetail({ position: 3 });
		const onReorder = vi.fn().mockResolvedValue(true);
		const onRemove = vi.fn().mockResolvedValue(true);
		render(
			<WorkWaitingQueueDetail
				entry={entryOf(detail)}
				initialDetail={detail}
				nowMs={nowMs}
				onReorder={onReorder}
				onRemove={onRemove}
			/>,
		);

		fireEvent.click(
			screen.getByRole("button", { name: t("work.queue.action.moveToFront") }),
		);
		await waitFor(() =>
			expect(onReorder).toHaveBeenCalledWith(expect.anything(), "first"),
		);

		fireEvent.click(
			screen.getByRole("button", { name: t("work.queue.action.takeOut") }),
		);
		await waitFor(() => expect(onRemove).toHaveBeenCalledTimes(1));
	});

	it("names the remote server in the detail header in English and Korean", () => {
		const detail = makeDetail({ position: 1 });
		const remoteEntry: QueuedWorkEntry = {
			key: queueItemKey("ssh-build-box", detail.queueId),
			profileId: "ssh-build-box",
			item: detail,
		};
		const { container, rerender } = render(
			<WorkWaitingQueueDetail
				entry={remoteEntry}
				initialDetail={detail}
				nowMs={nowMs}
				serverName="build-box"
			/>,
		);
		expect(
			container.querySelector('[data-slot="work-queue-detail-meta"]')
				?.textContent,
		).toBe(`#1 in line on build-box · Added ${dayAndClockIn("en", createdMs, nowMs)}`);
		expect(container.querySelector('[data-slot="work-queue-detail-reason"]')?.textContent).toBe(
			"Waits for room on build-box (4 of 4 working). Press Start now, or raise the limit on build-box with `dure runs queue limit`.",
		);

		setLang("ko");
		rerender(
			<WorkWaitingQueueDetail
				entry={remoteEntry}
				initialDetail={detail}
				nowMs={nowMs}
				serverName="build-box"
			/>,
		);
		expect(
			container.querySelector('[data-slot="work-queue-detail-meta"]')
				?.textContent,
		).toBe(`build-box 대기 #1 · ${dayAndClockIn("ko", createdMs, nowMs)} 추가`);
		expect(container.querySelector('[data-slot="work-queue-detail-reason"]')?.textContent).toBe(
			"build-box에 자리가 날 때까지 기다립니다(4/4 작업 중). 지금 시작을 누르거나 build-box에서 `dure runs queue limit` 명령으로 한도를 늘리세요.",
		);
	});
});
