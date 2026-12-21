import { readFileSync } from "node:fs";
import { fileURLToPath, URL } from "node:url";
import { describe, expect, it } from "vitest";
import { startAlertingWindowServices } from "@/lib/workspace/alertingWindowServices";

function recorder() {
	const calls: string[] = [];
	const service = (name: string) => () => {
		calls.push(`start:${name}`);
		return () => calls.push(`stop:${name}`);
	};
	const services = {
		installAttentionNotifier: service("attention"),
		installNoticeFeed: service("notices"),
		installMutes: service("mutes"),
		installAlertRules: service("alert-rules"),
		installAppIconBadge: service("app-icon-badge"),
		installMenuBarItem: service("menu-bar-item"),
		installQuickMessageHost: service("quick-message-host"),
		installQuickMessageShortcut: service("quick-message-shortcut"),
		installHostObservation: service("host-observation"),
	};
	return { calls, service, services };
}

describe("startAlertingWindowServices", () => {
	it("starts the app's alerts in main, which observes the Hosts itself", () => {
		const { calls, services } = recorder();
		const stop = startAlertingWindowServices("main", services);
		expect(calls).toEqual([
			"start:attention",
			"start:notices",
			"start:mutes",
			"start:alert-rules",
			"start:app-icon-badge",
			"start:menu-bar-item",
			"start:quick-message-host",
			"start:quick-message-shortcut",
		]);
		stop();
		expect(calls.slice(8)).toEqual([
			"stop:quick-message-shortcut",
			"stop:quick-message-host",
			"stop:menu-bar-item",
			"stop:app-icon-badge",
			"stop:alert-rules",
			"stop:mutes",
			"stop:notices",
			"stop:attention",
		]);
	});

	it("observes the Hosts in main's place once the alerts listen", () => {
		const { calls, services } = recorder();
		const stop = startAlertingWindowServices("stand-in", services);
		expect(calls).toEqual([
			"start:attention",
			"start:notices",
			"start:mutes",
			"start:alert-rules",
			"start:app-icon-badge",
			"start:menu-bar-item",
			"start:quick-message-host",
			"start:quick-message-shortcut",
			"start:host-observation",
		]);
		stop();
		expect(calls.slice(9)).toEqual([
			"stop:host-observation",
			"stop:quick-message-shortcut",
			"stop:quick-message-host",
			"stop:menu-bar-item",
			"stop:app-icon-badge",
			"stop:alert-rules",
			"stop:mutes",
			"stop:notices",
			"stop:attention",
		]);
	});

	it("stops what started when a later one fails to start", () => {
		const { calls, services } = recorder();
		const failure = new Error("Hosts unavailable");
		expect(() =>
			startAlertingWindowServices("stand-in", {
				...services,
				installHostObservation: () => {
					throw failure;
				},
			}),
		).toThrow(failure);
		expect(calls).toEqual([
			"start:attention",
			"start:notices",
			"start:mutes",
			"start:alert-rules",
			"start:app-icon-badge",
			"start:menu-bar-item",
			"start:quick-message-host",
			"start:quick-message-shortcut",
			"stop:quick-message-shortcut",
			"stop:quick-message-host",
			"stop:menu-bar-item",
			"stop:app-icon-badge",
			"stop:alert-rules",
			"stop:mutes",
			"stop:notices",
			"stop:attention",
		]);
	});

	it("follows the alerting window once for every window's whole life", () => {
		const app = readFileSync(
			fileURLToPath(new URL("../../App.tsx", import.meta.url)),
			"utf8",
		);
		expect(app).toMatch(
			/\n\s+useEffect\(\(\) => whileAlertingWindow\(startAlertingWindowServices\), \[\]\);\n/,
		);
		expect(app.match(/whileAlertingWindow\(/g)).toHaveLength(1);
		expect(app.match(/startAlertingWindowServices\b/g)).toHaveLength(2);
	});
});
