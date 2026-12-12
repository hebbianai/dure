import { beforeEach, expect, it } from "vitest";
import { recoverPanesInTurn } from "@/lib/sessions/managed/recoverPanesInTurn";
import {
	clearHmuxPaneHealth,
	getHmuxPaneHealth,
} from "@/lib/terminal/hmuxPaneHealthStore";

const panes = ["one", "two", "three"].map((panelId) => ({
	desktopId: "space",
	panelId,
}));
const states = () =>
	panes.map(({ panelId }) => getHmuxPaneHealth(`space:${panelId}`)?.state);

beforeEach(() => {
	for (const { panelId } of panes) clearHmuxPaneHealth(`space:${panelId}`);
});

it("shows every waiting pane, and each only until its own turn ends", async () => {
	const seen: unknown[] = [];
	await recoverPanesInTurn(panes, "reboot", async (pane, fail) => {
		seen.push([pane.panelId, ...states()]);
		if (pane.panelId === "two") fail("refused");
		return pane.panelId === "one";
	});
	expect(seen).toEqual([
		["one", "recovering", "recovering", "recovering"],
		["two", undefined, "recovering", "recovering"],
		["three", undefined, "error", "recovering"],
	]);
	expect(states()).toEqual([undefined, "error", undefined]);
});

it("leaves no pane recovering when a turn throws", async () => {
	await expect(
		recoverPanesInTurn(panes, "reboot", async () => {
			throw new Error("unexpected");
		}),
	).rejects.toThrow("unexpected");
	expect(states()).toEqual([undefined, undefined, undefined]);
});
