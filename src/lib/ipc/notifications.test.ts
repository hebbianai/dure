import { beforeEach, describe, expect, it, vi } from "vitest";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import {
	notificationBackendFailure,
	notificationClickQaArm,
	notificationClickQaAuthorize,
	notificationClickQaBegin,
	notificationClickQaComplete,
	notificationClickQaContext,
	notificationClickQaExit,
	notificationClickQaFail,
	notificationClickQaTargetIsReady,
	notificationClickQaTargetReady,
	notificationRequestAuthorization,
	notificationStatus,
} from "./notifications";

describe("notificationBackendFailure", () => {
	beforeEach(() => {
		invoke.mockReset();
	});

	it("preserves a typed receipt when the native IPC itself is unavailable", () => {
		expect(notificationBackendFailure(new Error("backend skew"))).toEqual({
			accepted: false,
			authorization: "unknown",
			sender: "unknown",
			bundleIdentifier: "io.hebbian.ade",
			presentation: "unknown",
			reason: "backend-error",
			detail: "Error: backend skew",
		});
	});

	it("reads the permission from the app's own adapter and asks nothing else", async () => {
		const status = {
			authorization: "authorized",
			sender: "dure-app",
			bundleIdentifier: "io.hebbian.ade",
			presentation: "unknown",
		};
		invoke.mockResolvedValue(status);

		await expect(notificationStatus()).resolves.toEqual(status);
		await expect(notificationRequestAuthorization()).resolves.toEqual(status);
		expect(invoke.mock.calls).toEqual([
			["notification_status"],
			["notification_request_authorization"],
		]);
	});

	it("keeps every signed click QA command behind the typed IPC boundary", async () => {
		invoke.mockResolvedValue({ stage: "preparing" });
		const observation = {
			windowLabel: "win-notification-click-controller",
			activeSpaceId: "desktop-b",
			panelId: "agent:qa",
			panelActiveCount: 1,
			activationQueueEmpty: true,
			window: { visible: true, minimized: false, focused: true },
		};

		await notificationClickQaContext();
		await notificationClickQaTargetReady("a".repeat(32));
		await notificationClickQaTargetIsReady("a".repeat(32), "win-target");
		await notificationClickQaAuthorize("a".repeat(32));
		await notificationClickQaBegin("a".repeat(32), "cold-start");
		await notificationClickQaArm("a".repeat(32), "terminating", "agent:decoy");
		await notificationClickQaComplete("a".repeat(32), observation);
		await notificationClickQaFail("a".repeat(32), "failure");
		await notificationClickQaExit("a".repeat(32));

		expect(invoke.mock.calls).toEqual([
			["notification_click_qa_context"],
			["notification_click_qa_target_ready", { runId: "a".repeat(32) }],
			[
				"notification_click_qa_target_is_ready",
				{ runId: "a".repeat(32), windowLabel: "win-target" },
			],
			[
				"notification_click_qa_authorize",
				{ runId: "a".repeat(32), explicitUserOptIn: true },
			],
			[
				"notification_click_qa_begin",
				{ runId: "a".repeat(32), scenario: "cold-start" },
			],
			[
				"notification_click_qa_arm",
				{
					runId: "a".repeat(32),
					presentation: "terminating",
					activePanelId: "agent:decoy",
				},
			],
			[
				"notification_click_qa_complete",
				{ runId: "a".repeat(32), observation },
			],
			[
				"notification_click_qa_fail",
				{ runId: "a".repeat(32), reason: "failure" },
			],
			["notification_click_qa_exit", { runId: "a".repeat(32) }],
		]);
	});
});
