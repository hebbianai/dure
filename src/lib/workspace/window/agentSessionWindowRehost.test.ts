import { expect, it, vi } from "vitest";
import { agentSessionRehost } from "./agentSessionWindowRehost";

it("ignores malformed update snapshots without losing a later valid offer or the pane's withdrawal", async () => {
	const source = { sourceWindowLabel: "main", paneId: "agent:one" };
	const offer = {
		version: "0.3.81",
		refreshing: false,
		refused: false,
		rowText: null,
	};
	let deliver: (value: unknown) => void = () => {};
	const mirror = agentSessionRehost.mirror(
		source,
		async () => ({
			kind: "agent_rehost_watched",
			sequence: 1,
			presentation: {},
		}),
		{
			currentWindowLabel: () => "large",
			emitPresentation: vi.fn(),
			listenPresentation: async (listener) => {
				deliver = listener;
				return () => {};
			},
		},
	);
	const seen = vi.fn();
	const stop = mirror.watch(seen);
	try {
		await new Promise((resolve) => setTimeout(resolve, 0));
		for (const patch of [
			{ version: 1 },
			{ version: "" },
			{ version: "1".repeat(1024) },
			{ version: "not a release" },
			{ version: "0.3" },
			{ rowText: {} },
			{ rowText: "x".repeat(8192) },
			{ refused: true },
			{ refused: "no" },
			{ refreshing: 0 },
		]) {
			deliver({
				...source,
				sequence: 99,
				presentation: { ...offer, ...patch },
			});
		}
		expect(seen).not.toHaveBeenCalled();
		deliver({
			...source,
			sequence: 2,
			presentation: { ...offer, candidate: "ignored" },
		});
		expect(seen).toHaveBeenCalledExactlyOnceWith(offer);
		deliver({ ...source, sequence: 3, presentation: null });
		expect(seen).toHaveBeenLastCalledWith(null);
	} finally {
		stop();
	}
});
