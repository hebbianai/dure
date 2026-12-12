import { describe, expect, it, vi } from "vitest";
import {
	startAlertingWindowServices,
	startMainStandInServices,
} from "@/lib/workspace/alertingWindowServices";

function recorder() {
	const calls: string[] = [];
	const service = (name: string) => () => {
		calls.push(`start:${name}`);
		return () => calls.push(`stop:${name}`);
	};
	return { calls, service };
}

describe("startAlertingWindowServices", () => {
	it("starts the app's alerts together and stops them newest first", () => {
		const { calls, service } = recorder();
		const stop = startAlertingWindowServices({
			installAttentionNotifier: service("attention"),
			installAppIconBadge: service("app-icon-badge"),
			installNotificationActivation: service("notification-activation"),
		});
		expect(calls).toEqual([
			"start:attention",
			"start:app-icon-badge",
			"start:notification-activation",
		]);
		stop();
		expect(calls.slice(3)).toEqual([
			"stop:notification-activation",
			"stop:app-icon-badge",
			"stop:attention",
		]);
	});

	it("stops what started when a later one fails to start", () => {
		const { calls, service } = recorder();
		const failure = new Error("activation unavailable");
		expect(() =>
			startAlertingWindowServices({
				installAttentionNotifier: service("attention"),
				installAppIconBadge: service("app-icon-badge"),
				installNotificationActivation: () => {
					throw failure;
				},
			}),
		).toThrow(failure);
		expect(calls).toEqual([
			"start:attention",
			"start:app-icon-badge",
			"stop:app-icon-badge",
			"stop:attention",
		]);
	});
});

describe("startMainStandInServices", () => {
	it("observes the agents' Hosts until stopped", () => {
		const { calls, service } = recorder();
		const installHostObservation = vi.fn(service("host-observation"));
		const stop = startMainStandInServices({ installHostObservation });
		expect(calls).toEqual(["start:host-observation"]);
		stop();
		expect(calls).toEqual(["start:host-observation", "stop:host-observation"]);
	});
});
