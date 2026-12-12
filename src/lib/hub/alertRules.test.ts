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

function setPrefs(prefs: Partial<NotifyPrefs>) {
	mocks.store.setState({
		notifyPrefs: { ...mocks.store.getState().notifyPrefs, ...prefs },
	});
}

function publish() {
	const send = vi.fn(async (_managedAgentDone: boolean) => undefined);
	const stop = publishHubAlertRules(send);
	return { send, stop };
}

beforeEach(() => {
	mocks.store.setState({ notifyPrefs: {} });
});

describe("publishHubAlertRules", () => {
	it("tells the rule at startup, off when the settings never named it", () => {
		const { send, stop } = publish();
		expect(send.mock.calls).toEqual([[false]]);
		stop();
	});

	it("tells the rule the person turned on before startup", () => {
		setPrefs({ managedAgentDone: true });
		const { send, stop } = publish();
		expect(send.mock.calls).toEqual([[true]]);
		stop();
	});

	it("tells each change of the rule, and no other change, until cleanup", () => {
		const { send, stop } = publish();
		setPrefs({ managedAgentDone: true });
		setPrefs({ sound: "Ping", agentDone: false });
		setPrefs({ managedAgentDone: false });
		expect(send.mock.calls).toEqual([[false], [true], [false]]);

		stop();
		setPrefs({ managedAgentDone: true });
		expect(send).toHaveBeenCalledTimes(3);
	});

	it("goes on after a send that failed", async () => {
		const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
		const send = vi.fn(async (_managedAgentDone: boolean) => {
			throw new Error("no hub");
		});
		const stop = publishHubAlertRules(send);
		setPrefs({ managedAgentDone: true });
		await vi.waitFor(() => expect(warn).toHaveBeenCalledTimes(2));
		expect(send.mock.calls).toEqual([[false], [true]]);
		stop();
		warn.mockRestore();
	});

	it("is published by the main window for as long as it is open", () => {
		const app = readFileSync(
			fileURLToPath(new URL("../../App.tsx", import.meta.url)),
			"utf8",
		);
		expect(app).toContain(
			"isMainWindow() ? publishHubAlertRules(hubPublishAlertRules) : undefined",
		);
	});
});
