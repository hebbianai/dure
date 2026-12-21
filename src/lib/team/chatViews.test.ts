import { describe, expect, it, vi } from "vitest";

type Handler = (event: { payload: unknown }) => void;
const bridge = vi.hoisted(() => ({
	listeners: [] as {
		event: string;
		target?: string;
		handler: Handler;
		stopped: boolean;
	}[],
}));
const told = vi.hoisted(() => vi.fn(async (_event: string, _payload: unknown) => {}));
// This window, for what it tells of itself.
vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: "main" }),
}));
vi.mock("@/lib/platform/tauriBridge", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/platform/tauriBridge")>()),
	emitWhenReady: told,
	listenWhenReady: vi.fn(
		async (
			event: string,
			handler: Handler,
			options?: { target?: { label: string } },
		) => {
			const listener = {
				event,
				target: options?.target?.label,
				handler,
				stopped: false,
			};
			bridge.listeners.push(listener);
			return () => {
				listener.stopped = true;
			};
		},
	),
}));

import {
	chatViewTeller,
	createChatViews,
	followWindowChatViews,
	listenChatViews,
	readChatViews,
	viewShows,
	windowChatViews,
} from "@/lib/team/chatViews";

function fire(event: string, payload: unknown, target?: string) {
	for (const listener of bridge.listeners) {
		if (
			!listener.stopped &&
			listener.event === event &&
			listener.target === target
		)
			listener.handler({ payload });
	}
}

const view = { organization: "studio", conversation: "design", latest: true };

describe("viewShows", () => {
	it("shows a top-level message while its conversation's newest message is on screen", () => {
		expect(
			viewShows(view, { organization: "studio", conversation: "design" }),
		).toBe(true);
		expect(
			viewShows(
				{ ...view, latest: false },
				{ organization: "studio", conversation: "design" },
			),
		).toBe(false);
		expect(
			viewShows(view, { organization: "studio", conversation: "dm-ray" }),
		).toBe(false);
		expect(
			viewShows(view, { organization: "home", conversation: "design" }),
		).toBe(false);
	});

	it("shows a reply only while its own thread is open with its newest reply on screen", () => {
		const reply = { organization: "studio", conversation: "design", thread: 3 };
		expect(viewShows(view, reply)).toBe(false);
		expect(
			viewShows({ ...view, thread: { root: 3, latest: true } }, reply),
		).toBe(true);
		expect(
			viewShows({ ...view, thread: { root: 3, latest: false } }, reply),
		).toBe(false);
		expect(
			viewShows({ ...view, thread: { root: 4, latest: true } }, reply),
		).toBe(false);
	});
});

describe("createChatViews", () => {
	it("keeps the latest views each window said, and forgets one that shows nothing", () => {
		const views = createChatViews();
		const place = { organization: "studio", conversation: "design" };
		views.said("main", [view]);
		expect(views.shows(place)).toBe(true);
		views.said("main", []);
		expect(views.shows(place)).toBe(false);
		views.said("win-1-0", [{ ...view, latest: false }]);
		views.said("main", [{ ...view, conversation: "dm-ray" }]);
		expect(views.shows(place)).toBe(false);
		views.said("win-1-0", [view]);
		expect(views.shows(place)).toBe(true);
	});

	it("shows every conversation a window has side by side", () => {
		const views = createChatViews();
		const beside = { ...view, conversation: "dm-ray" };
		views.said("main", [view, beside]);
		expect(views.shows({ organization: "studio", conversation: "design" })).toBe(true);
		expect(views.shows({ organization: "studio", conversation: "dm-ray" })).toBe(true);
		views.said("main", [beside]);
		expect(views.shows({ organization: "studio", conversation: "design" })).toBe(false);
		expect(views.shows({ organization: "studio", conversation: "dm-ray" })).toBe(true);
	});
});

describe("chatViewTeller", () => {
	it("tells what every view of this window shows, each for itself", () => {
		const place = (conversation: string) => ({ organization: "studio", conversation });
		const one = chatViewTeller();
		const other = chatViewTeller();
		one(view);
		other({ ...view, conversation: "dm-ray" });
		expect(windowChatViews.shows(place("design"))).toBe(true);
		expect(windowChatViews.shows(place("dm-ray"))).toBe(true);
		const beside = { ...view, conversation: "dm-ray" };
		expect(told).toHaveBeenLastCalledWith("team:chat-view", { window: "main", value: [view, beside] });
		// One that goes takes only its own with it.
		one(null);
		expect(windowChatViews.shows(place("design"))).toBe(false);
		expect(windowChatViews.shows(place("dm-ray"))).toBe(true);
		expect(told).toHaveBeenLastCalledWith("team:chat-view", { window: "main", value: [beside] });
		other(null);
		expect(windowChatViews.shows(place("dm-ray"))).toBe(false);
		expect(told).toHaveBeenLastCalledWith("team:chat-view", { window: "main", value: [] });
	});
});

describe("readChatViews", () => {
	it("reads the views another window told of, and nothing else", () => {
		expect(readChatViews([])).toEqual([]);
		expect(
			readChatViews([{ ...view, thread: { root: 3, latest: false } }, { ...view, conversation: "dm-ray" }]),
		).toEqual([
			{ ...view, thread: { root: 3, latest: false } },
			{ ...view, conversation: "dm-ray" },
		]);
		expect(
			readChatViews([{ ...view, thread: { root: "3", latest: true } }]),
		).toEqual([view]);
		// One that doesn't read as a view: nothing of it is taken.
		expect(
			readChatViews([view, { organization: "studio", conversation: "design" }]),
		).toBeUndefined();
		expect(readChatViews(view)).toBeUndefined();
		expect(readChatViews(null)).toBeUndefined();
		expect(readChatViews("design")).toBeUndefined();
	});
});

describe("listenChatViews", () => {
	it("keeps what other windows tell, and forgets a window once it is destroyed", async () => {
		const views = createChatViews();
		const stop = listenChatViews(views);
		await vi.waitFor(() => expect(bridge.listeners).toHaveLength(1));
		const place = { organization: "studio", conversation: "design" };
		fire("team:chat-view", { window: "win-1-0", value: [view] });
		expect(views.shows(place)).toBe(true);
		fire("team:chat-view", {
			window: "win-1-0",
			value: [{ organization: "studio" }],
		});
		expect(views.shows(place)).toBe(true);
		await vi.waitFor(() => expect(bridge.listeners).toHaveLength(2));
		// Gone before it could say it shows nothing.
		fire("tauri://destroyed", null, "win-1-0");
		expect(views.shows(place)).toBe(false);
		stop();
		fire("team:chat-view", { window: "win-1-0", value: [view] });
		expect(views.shows(place)).toBe(false);
		expect(bridge.listeners.every((listener) => listener.stopped)).toBe(true);
	});
});

describe("followWindowChatViews", () => {
	it("shares one listener among those that read the window's views, until the last lets go", async () => {
		bridge.listeners.length = 0;
		const told = () =>
			bridge.listeners.filter((each) => each.event === "team:chat-view");
		const alerts = followWindowChatViews();
		const notices = followWindowChatViews();
		await vi.waitFor(() => expect(told()).toHaveLength(1));
		const place = { organization: "studio", conversation: "design" };
		fire("team:chat-view", { window: "win-2-0", value: [view] });
		expect(windowChatViews.shows(place)).toBe(true);
		alerts();
		// A second stop of the same share lets go of nothing more.
		alerts();
		expect(told()[0].stopped).toBe(false);
		expect(windowChatViews.shows(place)).toBe(true);
		notices();
		expect(told()[0].stopped).toBe(true);
		// Unheard, what the other windows said is forgotten, not left stale.
		expect(windowChatViews.shows(place)).toBe(false);
		// Followed again, it listens again.
		const again = followWindowChatViews();
		await vi.waitFor(() => expect(told()).toHaveLength(2));
		expect(told()[1].stopped).toBe(false);
		again();
		expect(told()[1].stopped).toBe(true);
	});
});
