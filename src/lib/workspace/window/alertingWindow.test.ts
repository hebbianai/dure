import { describe, expect, it, vi } from "vitest";
import {
	type AlertingWindowRole,
	alertingWindowLabel,
	isAlertingWindow,
	whileAlertingWindow,
} from "@/lib/workspace/window/alertingWindow";
import type { OpenWindows } from "@/lib/workspace/window/openWindows";

describe("alertingWindowLabel", () => {
	it("is the main window while it is open", () => {
		expect(alertingWindowLabel(["win-200-0", "main", "win-100-1"])).toBe(
			"main",
		);
	});

	it("is the full window torn out first once main is closed", () => {
		expect(
			alertingWindowLabel([
				"win-1700000000200-0",
				"win-1700000000100-3",
				"win-1700000000100-1",
			]),
		).toBe("win-1700000000100-1");
		// Numbers, not text: 99 ms came before 100 ms.
		expect(alertingWindowLabel(["win-100-0", "win-99-0"])).toBe("win-99-0");
	});

	it("is never a window that is not a full one", () => {
		expect(
			alertingWindowLabel(["win-popout-desk-1", "diff-1", "win-300-0"]),
		).toBe("win-300-0");
		expect(
			alertingWindowLabel(["win-popout-desk-1", "settings"]),
		).toBeUndefined();
		expect(alertingWindowLabel([])).toBeUndefined();
	});
});

const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

/** The app's windows as one window sees them, opened and closed by hand. */
function appWindows(own: string, open: string[]) {
	let labels = [...open];
	const listeners = new Set<() => void>();
	const windows: OpenWindows = {
		own,
		labels: vi.fn(async () => [...labels]),
		listenChanged: vi.fn(async (onChange: () => void) => {
			listeners.add(onChange);
			return () => listeners.delete(onChange);
		}),
	};
	return {
		windows,
		listening: () => listeners.size,
		async change(next: string[]) {
			labels = [...next];
			for (const listener of listeners) listener();
			await flush();
		},
	};
}

/** A service that records when it runs, and as what. */
function service() {
	const runs: string[] = [];
	const start = vi.fn((role: AlertingWindowRole) => {
		runs.push("start");
		roles.push(role);
		return () => runs.push("stop");
	});
	const roles: AlertingWindowRole[] = [];
	return { runs, roles, start };
}

describe("isAlertingWindow", () => {
	it("is main without asking which windows are open", async () => {
		const { windows } = appWindows("main", []);
		await expect(isAlertingWindow(windows)).resolves.toBe(true);
		expect(windows.labels).not.toHaveBeenCalled();
	});

	it("is a torn-out window only while it takes main's place", async () => {
		const app = appWindows("win-100-0", ["main", "win-100-0"]);
		await expect(isAlertingWindow(app.windows)).resolves.toBe(false);
		await app.change(["win-100-0", "win-200-0"]);
		await expect(isAlertingWindow(app.windows)).resolves.toBe(true);
	});
});

describe("whileAlertingWindow", () => {
	it("runs in main for its whole life, without following windows", () => {
		const { windows } = appWindows("main", ["main"]);
		const { runs, roles, start } = service();
		const stop = whileAlertingWindow(start, windows);
		expect(runs).toEqual(["start"]);
		expect(roles).toEqual(["main"]);
		stop();
		expect(runs).toEqual(["start", "stop"]);
		expect(windows.labels).not.toHaveBeenCalled();
		expect(windows.listenChanged).not.toHaveBeenCalled();
	});

	it("takes over in a torn-out window while main is closed and hands back when it returns", async () => {
		const app = appWindows("win-100-0", ["main", "win-100-0"]);
		const { runs, roles, start } = service();
		const stop = whileAlertingWindow(start, app.windows);
		await flush();
		expect(runs).toEqual([]);

		await app.change(["win-100-0"]);
		expect(runs).toEqual(["start"]);
		expect(roles).toEqual(["stand-in"]);
		// A window that opens or closes without changing who alerts changes nothing.
		await app.change(["win-100-0", "diff-1"]);
		expect(runs).toEqual(["start"]);

		await app.change(["main", "win-100-0", "diff-1"]);
		expect(runs).toEqual(["start", "stop"]);
		await app.change(["win-100-0"]);
		expect(runs).toEqual(["start", "stop", "start"]);

		stop();
		expect(runs).toEqual(["start", "stop", "start", "stop"]);
		expect(app.listening()).toBe(0);
	});

	it("leaves it to the window torn out first, until that one closes", async () => {
		const app = appWindows("win-200-0", ["win-100-0", "win-200-0"]);
		const { runs, start } = service();
		const stop = whileAlertingWindow(start, app.windows);
		await flush();
		expect(runs).toEqual([]);
		await app.change(["win-200-0"]);
		expect(runs).toEqual(["start"]);
		stop();
	});

	it("acts on the latest answer only", async () => {
		const answers: Array<(labels: string[]) => void> = [];
		const listeners = new Set<() => void>();
		const windows: OpenWindows = {
			own: "win-100-0",
			labels: () => new Promise((resolve) => answers.push(resolve)),
			listenChanged: async (onChange) => {
				listeners.add(onChange);
				return () => listeners.delete(onChange);
			},
		};
		const { runs, start } = service();
		const stop = whileAlertingWindow(start, windows);
		await flush();
		for (const listener of listeners) listener();
		// The asks so far: on start, once subscribed, and on the change.
		expect(answers).toHaveLength(3);
		// The latest answer comes first: main is back.
		answers[2](["main", "win-100-0"]);
		await flush();
		// Earlier answers that said main was closed come too late to count.
		answers[0](["win-100-0"]);
		answers[1](["win-100-0"]);
		await flush();
		expect(runs).toEqual([]);
		stop();
	});

	it("keeps what it runs when it cannot tell which windows are open", async () => {
		const app = appWindows("win-100-0", ["win-100-0"]);
		const { runs, start } = service();
		const stop = whileAlertingWindow(start, app.windows);
		await flush();
		expect(runs).toEqual(["start"]);
		vi.mocked(app.windows.labels).mockRejectedValueOnce(new Error("gone"));
		await app.change(["win-100-0"]);
		expect(runs).toEqual(["start"]);
		stop();
	});

	it("stops following windows it subscribed to after it was stopped", async () => {
		let subscribed: (stop: () => void) => void = () => undefined;
		const unsubscribe = vi.fn();
		const windows: OpenWindows = {
			own: "win-100-0",
			labels: async () => ["win-100-0"],
			listenChanged: () =>
				new Promise((resolve) => {
					subscribed = resolve;
				}),
		};
		const { runs, start } = service();
		const stop = whileAlertingWindow(start, windows);
		await flush();
		expect(runs).toEqual(["start"]);
		stop();
		expect(runs).toEqual(["start", "stop"]);
		subscribed(unsubscribe);
		await flush();
		expect(unsubscribe).toHaveBeenCalledOnce();
		expect(runs).toEqual(["start", "stop"]);
	});

	it("reports a start that fails and tries again on the next change", async () => {
		const report = vi
			.spyOn(console, "error")
			.mockImplementation(() => undefined);
		const app = appWindows("win-100-0", ["win-100-0"]);
		const failure = new Error("could not start");
		const start = vi
			.fn<() => () => void>()
			.mockImplementationOnce(() => {
				throw failure;
			})
			.mockImplementation(() => () => undefined);
		const stop = whileAlertingWindow(start, app.windows);
		await flush();
		expect(report).toHaveBeenCalledWith(
			"[alerting window] could not start",
			failure,
		);
		await app.change(["win-100-0"]);
		expect(start).toHaveBeenCalledTimes(2);
		stop();
		report.mockRestore();
	});
});
