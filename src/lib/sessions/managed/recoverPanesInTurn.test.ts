import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { recoverPanesInTurn } from "@/lib/sessions/managed/recoverPanesInTurn";
import {
	clearHmuxPaneHealth,
	getHmuxPaneHealth,
} from "@/lib/terminal/hmuxPaneHealthStore";
import { durableAppStorage } from "@/store";

const panes = ["one", "two", "three"].map((panelId) => ({
	desktopId: "space",
	panelId,
}));
const states = () =>
	panes.map(({ panelId }) => getHmuxPaneHealth(`space:${panelId}`)?.state);

beforeEach(() => {
	for (const { panelId } of panes) clearHmuxPaneHealth(`space:${panelId}`);
});
afterEach(() => {
	vi.restoreAllMocks();
});

it("shows every waiting pane, and each only until its own turn ends", async () => {
	const seen: unknown[] = [];
	await recoverPanesInTurn(panes, "reboot", async (pane, fail) => {
		seen.push([pane.panelId, ...states()]);
		if (pane.panelId === "two") fail("refused");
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

it("ends a turn once the new session is durable, or could not be written", async () => {
	const writes: Array<{ written(): void; refused(error: Error): void }> = [];
	vi.spyOn(durableAppStorage, "flush").mockImplementation(
		() =>
			new Promise((written, refused) => {
				writes.push({ written, refused });
			}),
	);
	const recovery = recoverPanesInTurn(
		panes.slice(0, 2),
		"reboot",
		async () => {},
	);
	await vi.waitFor(() => expect(writes).toHaveLength(1));
	expect(states()).toEqual(["recovering", "recovering", undefined]);
	writes[0]?.written();
	await vi.waitFor(() => expect(writes).toHaveLength(2));
	expect(states()).toEqual([undefined, "recovering", undefined]);
	writes[1]?.refused(new Error("storage is full"));
	await recovery;
	expect(states()).toEqual([undefined, undefined, undefined]);
});
