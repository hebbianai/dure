import { expect, it, vi } from "vitest";
import {
	resolveMountedWorkspaceWindow,
	waitForMountedWorkspaceWindow,
	type WorkspaceWindowCollector,
	type WorkspaceWindowObservation,
} from "./mountedWorkspaceWindow";

function sample(
	windowLabel: string,
	active = true,
): WorkspaceWindowObservation {
	return {
		desktopId: "destination",
		windowLabel,
		active,
		mount: {
			schemaVersion: 1,
			desktopId: "destination",
			dockviewId: `dock-${windowLabel}`,
			windowLabel,
			windowGeneration: `boot-${windowLabel}`,
		},
	};
}
function collector(
	observations: WorkspaceWindowObservation[],
	transform?: (value: unknown) => unknown,
): WorkspaceWindowCollector {
	let receive: ((value: unknown) => void) | undefined;
	return {
		currentWindowLabel: () => "main",
		listWindowLabels: async () =>
			observations.map((observation) => observation.windowLabel),
		readLocal: () =>
			observations.find(
				(observation) => observation.windowLabel === "main",
			) ?? { ...sample("main"), mount: null },
		listenResponse: async (callback) => {
			receive = callback;
			return () => {
				receive = undefined;
			};
		},
		emitRequest: async (label, request) => {
			const value = {
				requestId: request.requestId,
				sample: observations.find(
					(observation) => observation.windowLabel === label,
				),
			};
			receive?.(transform ? transform(value) : value);
		},
	};
}
it("selects the unique active mounted workspace from fresh observations", async () => {
	await expect(
		resolveMountedWorkspaceWindow(
			"destination",
			undefined,
			collector([sample("main", false), sample("win-100-2")]),
		),
	).resolves.toEqual(sample("win-100-2").mount);
});
it("requires explicit selection when two windows actively mount the destination", async () => {
	const values = [sample("main"), sample("win-100-2")];
	await expect(
		resolveMountedWorkspaceWindow("destination", undefined, collector(values)),
	).rejects.toMatchObject({ code: "pane_ambiguous" });
	await expect(
		resolveMountedWorkspaceWindow(
			"destination",
			"win-100-2",
			collector(values),
		),
	).resolves.toEqual(sample("win-100-2").mount);
});
it("does not use the local mount when the selected native window has no frontend mount", async () => {
	await expect(
		resolveMountedWorkspaceWindow(
			"destination",
			"win-100-2",
			collector([sample("main"), { ...sample("win-100-2"), mount: null }]),
		),
	).rejects.toMatchObject({ code: "pane_not_found" });
});
it("does not infer absence from an unanswered window", async () => {
	await expect(
		resolveMountedWorkspaceWindow(
			"destination",
			undefined,
			collector([sample("main"), sample("win-100-2")], () => null),
			5,
		),
	).rejects.toMatchObject({ code: "pane_not_found" });
});
it("rejects a reported mount belonging to a different workspace", async () => {
	await expect(
		resolveMountedWorkspaceWindow(
			"destination",
			undefined,
			collector([
				sample("main"),
				{
					...sample("win-100-2"),
					mount: { ...sample("win-100-2").mount!, desktopId: "other" },
				},
			]),
			5,
		),
	).rejects.toMatchObject({ code: "pane_not_found" });
});
it("waits for a window that is still loading for as long as the caller allows", async () => {
	vi.useFakeTimers();
	try {
		// The window is listed from the start, and answers once its page runs.
		let loaded = false;
		const transport = collector(
			[sample("main", false), sample("win-100-2")],
			(value) => (loaded ? value : null),
		);
		const brief = expect(
			waitForMountedWorkspaceWindow(
				"destination",
				"win-100-2",
				undefined,
				transport,
			),
		).rejects.toMatchObject({ code: "pane_not_found" });
		await vi.advanceTimersByTimeAsync(5_600);
		await brief;
		const patient = waitForMountedWorkspaceWindow(
			"destination",
			"win-100-2",
			30_000,
			transport,
		);
		setTimeout(() => {
			loaded = true;
		}, 12_000);
		await vi.advanceTimersByTimeAsync(13_000);
		await expect(patient).resolves.toEqual(sample("win-100-2").mount);
	} finally {
		vi.useRealTimers();
	}
});
it("stops waiting for a window that was closed while it loaded", async () => {
	vi.useFakeTimers();
	try {
		const windows = [sample("main", false), sample("win-100-2")];
		const transport = collector(windows, () => null);
		const waiting = expect(
			waitForMountedWorkspaceWindow(
				"destination",
				"win-100-2",
				30_000,
				transport,
			),
		).rejects.toMatchObject({ code: "pane_not_found" });
		await vi.advanceTimersByTimeAsync(2_000);
		windows.pop();
		// One more look, not the 28 seconds that were left.
		await vi.advanceTimersByTimeAsync(700);
		await waiting;
		expect(vi.getTimerCount()).toBe(0);
	} finally {
		vi.useRealTimers();
	}
});
