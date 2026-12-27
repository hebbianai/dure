import type { DockviewApi } from "dockview-react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { onDesktopPrewarmRequest } from "@/lib/workspace/desktop/desktopPrewarm";
import { mountSpace } from "@/lib/workspace/desktop/mountSpace";
import { dockviewRegistry } from "@/lib/workspace/dock/dockRegistry";
import { useStore } from "@/store";

const shows = vi.hoisted(() => vi.fn((_space: { id: string }) => true));
vi.mock("@/lib/workspace/window/spaceWindow", async (original) => ({
	...(await original<typeof import("@/lib/workspace/window/spaceWindow")>()),
	thisWindowShows: shows,
}));

const api = {} as DockviewApi;
const asked: string[] = [];
let stop: () => void;

beforeEach(() => {
	asked.length = 0;
	shows.mockReturnValue(true);
	useStore.setState({
		activeSpaceId: "front",
		spaces: [
			{ id: "front", name: "Front" },
			{ id: "cold", name: "Cold" },
		],
	} as never);
	// The deck mounts what is asked for.
	stop = onDesktopPrewarmRequest((spaceId) => {
		asked.push(spaceId);
		dockviewRegistry.set(spaceId, api);
	});
});
afterEach(() => {
	stop();
	dockviewRegistry.clear();
});

it("opens a Space this window hasn't opened, and leaves the one in front", async () => {
	await expect(mountSpace("cold")).resolves.toBe(api);
	expect(asked).toEqual(["cold"]);
	expect(useStore.getState().activeSpaceId).toBe("front");
	await expect(mountSpace("cold")).resolves.toBe(api);
	// Asked for again, so that it stays for the second command.
	expect(asked).toEqual(["cold", "cold"]);
});

it("opens no Space that is gone or that only its own window shows", async () => {
	await expect(mountSpace("gone")).resolves.toBeUndefined();
	shows.mockReturnValue(false);
	await expect(mountSpace("cold")).resolves.toBeUndefined();
	expect(asked).toEqual([]);
});
