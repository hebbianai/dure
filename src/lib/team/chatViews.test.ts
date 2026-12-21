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
vi.mock("@/lib/platform/tauriBridge", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/platform/tauriBridge")>()),
	emitWhenReady: vi.fn(async () => {}),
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
	createChatViews,
	followWindowChatViews,
	listenChatViews,
	readChatView,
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
	it("keeps the latest view each window said, and forgets one that shows nothing", () => {
		const views = createChatViews();
		const place = { organization: "studio", conversation: "design" };
		views.said("main", view);
		expect(views.shows(place)).toBe(true);
		views.said("main", null);
		expect(views.shows(place)).toBe(false);
		views.said("win-1-0", { ...view, latest: false });
		views.said("main", { ...view, conversation: "dm-ray" });
		expect(views.shows(place)).toBe(false);
		views.said("win-1-0", view);
		expect(views.shows(place)).toBe(true);
	});
});

describe("readChatView", () => {
	it("reads a view another window told of, and nothing else", () => {
		expect(readChatView(null)).toBeNull();
		expect(
			readChatView({ ...view, thread: { root: 3, latest: false } }),
		).toEqual({
			...view,
			thread: { root: 3, latest: false },
		});
		expect(
			readChatView({ ...view, thread: { root: "3", latest: true } }),
		).toEqual(view);
		expect(
			readChatView({ organization: "studio", conversation: "design" }),
		).toBeUndefined();
		expect(readChatView("design")).toBeUndefined();
	});
});

describe("listenChatViews", () => {
	it("keeps what other windows tell, and forgets a window once it is destroyed", async () => {
		const views = createChatViews();
		const stop = listenChatViews(views);
		await vi.waitFor(() => expect(bridge.listeners).toHaveLength(1));
		const place = { organization: "studio", conversation: "design" };
		fire("team:chat-view", { window: "win-1-0", value: view });
		expect(views.shows(place)).toBe(true);
		fire("team:chat-view", {
			window: "win-1-0",
			value: { organization: "studio" },
		});
		expect(views.shows(place)).toBe(true);
		await vi.waitFor(() => expect(bridge.listeners).toHaveLength(2));
		// Gone before it could say it shows nothing.
		fire("tauri://destroyed", null, "win-1-0");
		expect(views.shows(place)).toBe(false);
		stop();
		fire("team:chat-view", { window: "win-1-0", value: view });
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
		fire("team:chat-view", { window: "win-2-0", value: view });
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
