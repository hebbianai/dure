import { describe, expect, it, vi } from "vitest";

const broadcast = vi.hoisted(() => ({
	told: [] as [string, unknown][],
	hear: undefined as ((window: string, value: unknown) => void) | undefined,
	read: undefined as ((value: unknown) => unknown) | undefined,
	stopped: false,
}));
vi.mock("@/lib/platform/windowBroadcast", () => ({
	currentWindowLabel: () => "main",
	tellWindows: (event: string, value: unknown) =>
		broadcast.told.push([event, value]),
	hearWindows: (
		_event: string,
		read: (value: unknown) => unknown,
		heard: (window: string, value: unknown) => void,
	) => {
		broadcast.read = read;
		broadcast.hear = (window, value) => {
			const mark = read(value);
			if (mark !== undefined) heard(window, mark);
		};
		return () => {
			broadcast.stopped = true;
		};
	},
}));

import type {
	ReadMark,
	TeamClientStore,
} from "@/lib/team/client/teamClientStore";
import { readReadMark, shareReadMarks } from "@/lib/team/readMarkSharing";

function fakeStore() {
	const listeners = new Set<(mark: ReadMark) => void>();
	const heard: ReadMark[] = [];
	const store = {
		observeReadMarks(listener: (mark: ReadMark) => void) {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		heardReadMark: (mark: ReadMark) => heard.push(mark),
	};
	return {
		store: store as unknown as TeamClientStore,
		read: (mark: ReadMark) => {
			for (const listener of listeners) listener(mark);
		},
		heard,
		listeners,
	};
}

const mark = { organization: "studio", conversation: "dm-ray", seq: 7 };

describe("shareReadMarks", () => {
	it("tells every window what is read here, and shows read here what another window read", () => {
		const held = fakeStore();
		const stop = shareReadMarks(held.store);
		held.read(mark);
		expect(broadcast.told).toEqual([["team:read-mark", mark]]);
		broadcast.hear?.("win-1-0", { ...mark, seq: 9 });
		// This window's own word, heard back, changes nothing more.
		broadcast.hear?.("main", mark);
		broadcast.hear?.("win-1-0", { organization: "studio", seq: 3 });
		expect(held.heard).toEqual([{ ...mark, seq: 9 }]);
		stop();
		expect(held.listeners.size).toBe(0);
		expect(broadcast.stopped).toBe(true);
	});
});

describe("shareReadMarks in one window", () => {
	it("shows read in this window's other stores what is read in one, until it stops sharing", () => {
		const team = fakeStore();
		const work = fakeStore();
		const stopTeam = shareReadMarks(team.store);
		const stopWork = shareReadMarks(work.store);
		work.read(mark);
		expect(team.heard).toEqual([mark]);
		expect(work.heard).toEqual([]);
		stopWork();
		team.read({ ...mark, seq: 8 });
		expect(work.heard).toEqual([]);
		stopTeam();
	});
});

describe("readReadMark", () => {
	it("reads a mark, and nothing else", () => {
		expect(readReadMark(mark)).toEqual(mark);
		expect(readReadMark({ ...mark, seq: -1 })).toBeUndefined();
		expect(readReadMark({ ...mark, seq: 1.5 })).toBeUndefined();
		expect(readReadMark(null)).toBeUndefined();
	});
});
