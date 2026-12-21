import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { StoreApi } from "zustand";
import type { NotifyPrefs } from "@/lib/settings/notifyPrefs";

interface AppFacts {
	notifyPrefs: Partial<NotifyPrefs>;
}

const mocks = vi.hoisted(() => ({
	store: undefined as unknown as StoreApi<AppFacts>,
}));

vi.mock("@/store", async () => {
	const { create: createStore } = await import("zustand");
	mocks.store = createStore<AppFacts>(() => ({ notifyPrefs: {} }));
	return { useStore: mocks.store };
});

import { publishHubAlertRules } from "@/lib/hub/alertRules";
import type { HubAlertRules } from "@/lib/ipc/system";

function setPrefs(prefs: Partial<NotifyPrefs>) {
	mocks.store.setState({
		notifyPrefs: { ...mocks.store.getState().notifyPrefs, ...prefs },
	});
}

function publish() {
	const send = vi.fn(async (_rules: HubAlertRules) => undefined);
	const stop = publishHubAlertRules(send);
	return { send, stop };
}

beforeEach(() => {
	mocks.store.setState({ notifyPrefs: {} });
});

describe("publishHubAlertRules", () => {
	it("tells the rules at startup, by the defaults where the settings never named them", () => {
		const { send, stop } = publish();
		expect(send.mock.calls).toEqual([
			[{ managedAgentDone: false, agentMessages: true }],
		]);
		stop();
	});

	it("tells the rules the person set before startup", () => {
		setPrefs({ agentMessage: false });
		const { send, stop } = publish();
		expect(send.mock.calls).toEqual([
			[{ managedAgentDone: false, agentMessages: false }],
		]);
		stop();
	});

	it("never asks for finished turns, whatever an older build stored (#3124)", () => {
		setPrefs({ managedAgentDone: true } as never);
		const { send, stop } = publish();
		expect(send.mock.calls).toEqual([
			[{ managedAgentDone: false, agentMessages: true }],
		]);
		stop();
	});

	it("holds agents' messages while notifications are off, whatever their own switch says", () => {
		setPrefs({ enabled: false, agentMessage: true });
		const { send, stop } = publish();
		setPrefs({ enabled: true });
		setPrefs({ agentMessage: false });
		setPrefs({ enabled: false });
		setPrefs({ agentMessage: true });
		expect(send.mock.calls.map(([rules]) => rules.agentMessages)).toEqual([
			false,
			true,
			false,
		]);
		stop();
	});

	it("tells each change of the rules, and no other change, until cleanup", () => {
		const { send, stop } = publish();
		setPrefs({ agentMessage: false });
		setPrefs({ sound: "Ping", approvalRequired: false });
		setPrefs({ agentMessage: true });
		expect(send.mock.calls).toEqual([
			[{ managedAgentDone: false, agentMessages: true }],
			[{ managedAgentDone: false, agentMessages: false }],
			[{ managedAgentDone: false, agentMessages: true }],
		]);

		stop();
		setPrefs({ agentMessage: false });
		expect(send).toHaveBeenCalledTimes(3);
	});

	it("goes on after a send that failed", async () => {
		const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
		const send = vi.fn(async (_rules: HubAlertRules) => {
			throw new Error("no hub");
		});
		const stop = publishHubAlertRules(send);
		setPrefs({ agentMessage: false });
		await vi.waitFor(() => expect(warn).toHaveBeenCalledTimes(2));
		expect(send.mock.calls.map(([rules]) => rules.agentMessages)).toEqual([
			true,
			false,
		]);
		stop();
		warn.mockRestore();
	});

	it("is published by the window that shows the app's alerts, not by main alone", () => {
		const services = readFileSync(
			fileURLToPath(
				new URL("../workspace/alertingWindowServices.ts", import.meta.url),
			),
			"utf8",
		);
		expect(services).toContain(
			"installAlertRules: () => publishHubAlertRules(hubPublishAlertRules)",
		);
		const app = readFileSync(
			fileURLToPath(new URL("../../App.tsx", import.meta.url)),
			"utf8",
		);
		expect(app).not.toContain("publishHubAlertRules");
	});
});
