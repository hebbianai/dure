import { beforeEach, describe, expect, it, vi } from "vitest";
import type { RecentListRow } from "@/lib/team/recentConversations";
import { RESTING, workFixture } from "../qa/workFixture";
import { hubSessionOrigin } from "./allSessions";
import { createChatOnlyScreens } from "./chatOnlyScreen";
import type { agentWay } from "./homeListing";
import { t } from "./i18n";
import { type HubProbeSession, ipc } from "./ipc";
import type { TalkController } from "./talkViewOptions";

const made = vi.hoisted(() => ({
	views: [] as { row: string; view: TalkController; end: () => void; asks?: () => HTMLElement | undefined }[],
	sends: false,
	/** The card the conversation's agent asks with, as `talkAsk.ts` draws it. */
	askCard: vi.fn(),
	/** The question about a cloud agent's changes hears of the list (`talkCloud.ts`). */
	follow: vi.fn(),
	cloudRead: undefined as ((id: string, target: { boxId: string; agentId: string }, before?: number, limit?: number) => Promise<unknown>) | undefined,
}));
vi.mock("./talkAsk", () => ({ talkAskCard: made.askCard, talkAgentRow: () => undefined }));
vi.mock("./talkCloud", () => ({
	createTalkCloud: ({ read }: { read: typeof made.cloudRead }) => {
		made.cloudRead = read;
		return { follow: made.follow, card: () => undefined, dispose: vi.fn() };
	},
}));
vi.mock("./talkView", () => ({
	createTalkView: ({ row, asks }: { row: { conversation: string }; asks?: () => HTMLElement | undefined }) => {
		let end = () => {};
		const sent = made.sends ? new Promise<void>((resolve) => (end = resolve)) : undefined;
		const view = { mount: vi.fn(), setVisible: vi.fn(), told: vi.fn(), listed: vi.fn(), agentWorks: vi.fn(), asked: vi.fn(), post: vi.fn(async () => undefined), sent: () => sent, dispose: vi.fn() };
		made.views.push({ row: row.conversation, view, end: () => end(), asks });
		return view;
	},
}));

const talk = (conversation: string) => ({
	talk: {
		key: JSON.stringify(["hub-1", conversation]),
		source: { id: "hub-1", label: "Laptop" },
		row: {
			conversation,
			kind: "dm",
			with: [{ principal: "prn-login", kind: "agent", agentId: "agent-login", name: "login" }],
			unread: 0,
			asking: 0,
			lastReadSeq: 0,
		},
	} as unknown as RecentListRow,
});

describe("the conversation on screen", () => {
	const open = (agent: () => ReturnType<typeof agentWay> = () => ({})) =>
		createChatOnlyScreens({ copyText: async () => true, openLink: vi.fn(), holdBack: vi.fn(), agent, talking: vi.fn(), approvalGate: vi.fn() });
	const show = (screens: ReturnType<typeof open>, conversation: string) => {
		screens.render(talk(conversation), vi.fn());
		screens.sync(talk(conversation));
	};

	beforeEach(() => {
		made.views = [];
		made.sends = false;
	});

	it("keeps a resting Codebuff transcript readable without a wake hint or Write action", () => {
		const listing = workFixture(false, Date.now(), RESTING);
		const hub = listing.hubs.find((each) => each.sessions.some((row) => row.presentation?.restingSinceMs))!;
		const session = { ...hub.sessions.find((row) => row.presentation?.restingSinceMs)!, provider_id: "codebuff", last_conversation: true };
		const source = hubSessionOrigin({ kind: "hub", hubId: hub.hubId, hubLabel: hub.hubLabel, reachable: true, session });
		const screens = createChatOnlyScreens({
			copyText: async () => true, openLink: vi.fn(), holdBack: vi.fn(), agent: () => ({}),
			talking: vi.fn(), approvalGate: vi.fn(), write: vi.fn(),
			asks: { listing: () => listing, answers: () => ({}), open: vi.fn(), answer: vi.fn() },
		});
		try {
			const page = screens.render({ source, session }, vi.fn());
			expect(screens.restingWrite({ source, session })).toBeUndefined();
			expect(page.querySelector(".chat__closed button")).toBeNull();
			expect(page.querySelector(".chat__closed")?.textContent).toBe("Codebuff shut down on December 1, 2026. Choose another agent.");
			expect(page.textContent).not.toContain(t("chat.restingWake"));
		} finally {
			screens.dispose();
		}
	});

	it("keeps a resting Codebuff chat read-only but lets a running agent take messages", () => {
		const [hub] = workFixture(false).hubs;
		const screens = open();
		const show = (presentation: NonNullable<HubProbeSession["presentation"]>) => {
			const session = { ...hub!.sessions[0]!, provider_id: "codebuff", ready: true, lifecycle: "ready", agent_chat: true, presentation };
			const source = hubSessionOrigin({ kind: "hub", hubId: hub!.hubId, hubLabel: hub!.hubLabel, reachable: true, session });
			return screens.render({ source, session }, vi.fn());
		};
		try {
			const sleeping = show({ displayState: "exited", restingSinceMs: 1 });
			expect(sleeping.querySelector(".chat__composer")).toBeNull();
			expect(sleeping.querySelector(".chat__closed")?.textContent).toBe("Codebuff shut down on December 1, 2026. Choose another agent.");
			const running = show({ displayState: "working" });
			expect(running.querySelector(".chat__composer")).not.toBeNull();
			expect(running.querySelector(".chat__closed")).toBeNull();
			const rested = show({ displayState: "exited", restingSinceMs: 2 });
			expect(rested.querySelector(".chat__composer")).toBeNull();
			expect(rested.querySelector(".chat__closed")?.textContent).toBe("Codebuff shut down on December 1, 2026. Choose another agent.");
		} finally {
			screens.dispose();
		}
	});

	it("offers writing on a transcript opened offline only while its computer is available", () => {
		const listing = workFixture(false, Date.now(), RESTING);
		const hub = listing.hubs.find((each) => each.sessions.some((row) => row.presentation?.restingSinceMs))!;
		const session = { ...hub.sessions.find((row) => row.presentation?.restingSinceMs)!, last_conversation: true };
		let reachable = false;
		const source = hubSessionOrigin({ kind: "hub", hubId: hub.hubId, hubLabel: hub.hubLabel, reachable, session });
		const screen = { source, session };
		const screens = createChatOnlyScreens({
			copyText: async () => true, openLink: vi.fn(), holdBack: vi.fn(), agent: () => ({}),
			talking: vi.fn(), approvalGate: vi.fn(), write: vi.fn(),
			asks: {
				listing: () => ({ ...listing, hubs: [{ ...hub, reachable }] }),
				answers: () => ({}), open: vi.fn(), answer: vi.fn(),
			},
		});
		const page = screens.render(screen, vi.fn());
		const button = () => page.querySelector(".chat__closed button");
		expect(button()).toBeNull();
		reachable = true;
		screens.listed();
		expect(button()).not.toBeNull();
		reachable = false;
		screens.listed();
		expect(button()).toBeNull();
		screens.dispose();
	});

	it("uses the listing on the current failed turn when the timeline lacks the reason", async () => {
		const [hub] = workFixture(false).hubs;
		const session = {
			...hub!.sessions[0]!, session_class: "chat_owned", agent_chat: true,
			presentation: { displayState: "error" as const, turnFailure: { reason: "authentication_failed" } },
		};
		const read = vi.spyOn(ipc, "hubAgentChatTimeline").mockResolvedValue({
			outcome: "timeline", timeline: {
				provider_id: "claude", history_complete: true, latest: 2, pending: [], queued: [],
				items: [1, 2].map((sequence) => ({ kind: "status" as const, sequence, state: "turn_failed" })),
				latest_failure: { sequence: 2 },
			},
		});
		const source = hubSessionOrigin({ kind: "hub", hubId: hub!.hubId, hubLabel: hub!.hubLabel, reachable: true, session });
		const screens = createChatOnlyScreens({
			copyText: async () => true, openLink: vi.fn(), holdBack: vi.fn(), agent: () => ({}),
			talking: vi.fn(), approvalGate: vi.fn(),
		});
		const page = screens.render({ source, session }, vi.fn());
		try {
			document.body.append(page);
			screens.sync({ source, session });
			await vi.waitFor(() => expect([...page.querySelectorAll(".agent-chat__failure-sentence")].map((line) => line.textContent))
				.toEqual(["Turn failed", t("agents.chat.turnFailure.authenticationFailed")]));
		} finally {
			screens.dispose();
			read.mockRestore();
			page.remove();
		}
	});

	it("opens the current chat's account switch from a timeline failure on an older computer", async () => {
		const listing = workFixture(false);
		const [hub] = listing.hubs;
		const session = { ...hub.sessions[0], session_id: "chat-account", session_class: "chat_owned",
			agent_chat: true, presentation: { displayState: "error" as const } };
		const read = vi.spyOn(ipc, "hubAgentChatTimeline").mockResolvedValue({
			outcome: "timeline", timeline: {
				provider_id: "claude", history_complete: true, latest: 1, latest_failure: { sequence: 1 }, pending: [], queued: [],
				items: [{ kind: "status", sequence: 1, state: "turn_failed", reason: "authentication_failed" }],
			},
		});
		const change = vi.fn();
		const source = hubSessionOrigin({ kind: "hub", hubId: hub.hubId, hubLabel: hub.hubLabel, reachable: true, session });
		let reachable = true;
		const screens = createChatOnlyScreens({
			copyText: async () => true, openLink: vi.fn(), holdBack: vi.fn(), agent: () => ({}),
			talking: vi.fn(), approvalGate: vi.fn(),
			asks: {
				listing: () => ({ ...listing, hubs: [{ ...hub, reachable, sessions: [...hub.sessions, session] }] }),
				answers: () => ({}), open: vi.fn(), answer: vi.fn(),
				switchAccount: ({ view }) => () => change(view.row.sessionId),
			},
		});
		const page = screens.render({ source, session }, vi.fn());
		try {
			document.body.append(page);
			screens.sync({ source, session });
			await vi.waitFor(() => expect(page.querySelector(".agent-chat__failure")).not.toBeNull());
			const button = () => page.querySelector<HTMLButtonElement>(".agent-chat__failure button");
			expect(button()?.textContent).toBe(t("account.action"));
			button()?.click();
			expect(change).toHaveBeenCalledExactlyOnceWith("chat-account");
			reachable = false;
			screens.listed();
			expect(button()).toBeNull();
		} finally {
			screens.dispose();
			read.mockRestore();
			page.remove();
		}
	});

	it("follows the listing for the limit that stopped a Chat agent (#4588)", async () => {
		const listing = workFixture(false, Date.now());
		const [hub] = listing.hubs;
		const resetsAtMs = Date.now() + 3_600_000;
		const session = { ...hub!.sessions[0]!, session_id: "chat-1", session_class: "chat_owned", agent_chat: true, presentation: { displayState: "error" as const } };
		let presentation: HubProbeSession["presentation"] = session.presentation;
		const latest_failure = { sequence: 1 };
		const read = vi.spyOn(ipc, "hubAgentChatTimeline").mockImplementation(async () => ({
			outcome: "timeline",
			timeline: {
				provider_id: "claude",
				items: [{ kind: "status", sequence: 1, state: "turn_failed", reason: "usage_limit" }],
				history_complete: true, latest: 1, latest_failure, pending: [], queued: [],
			} as never,
		}));
		const source = hubSessionOrigin({ kind: "hub", hubId: hub!.hubId, hubLabel: hub!.hubLabel, reachable: true, session });
		const screens = createChatOnlyScreens({
			copyText: async () => true, openLink: vi.fn(), holdBack: vi.fn(), agent: () => ({}),
			talking: vi.fn(), approvalGate: vi.fn(),
			asks: {
				listing: () => ({ ...listing, hubs: [{ ...hub!, sessions: [{ ...session, presentation }] }] }),
				answers: () => ({}), open: vi.fn(), answer: vi.fn(),
			},
		});
		const page = screens.render({ source, session }, vi.fn());
		document.body.append(page);
		screens.sync({ source, session });
		await vi.waitFor(() => expect(page.querySelector(".agent-chat__failure")).not.toBeNull());
		const says = () => page.querySelector(".agent-chat__failure")?.textContent ?? "";
		expect(says()).not.toContain("Resets");
		// The reading came after the screen opened.
		presentation = { displayState: "error", limitResetsAtMs: resetsAtMs };
		screens.listed();
		expect(says()).toContain("Resets");
		const limited = { ...session, presentation };
		expect(screens.render({ source, session: limited }, vi.fn()).textContent).not.toContain("Limit reached");
		// It moved to another account.
		presentation = { displayState: "error" };
		screens.listed();
		expect(says()).not.toContain("Resets");
		screens.dispose();
		read.mockRestore();
		page.remove();
	});

	it("follows the listing for a Chat agent that goes on by itself after a passing fault (#4529)", async () => {
		const listing = workFixture(false, Date.now());
		const [hub] = listing.hubs;
		const session = { ...hub!.sessions[0]!, session_id: "chat-1", session_class: "chat_owned", agent_chat: true, presentation: { displayState: "waiting" as const } };
		let reachable = true;
		// The listing is still of the turn that failed.
		let presentation: HubProbeSession["presentation"] = { displayState: "working" };
		const read = vi.spyOn(ipc, "hubAgentChatTimeline").mockImplementation(async () => ({
			outcome: "timeline",
			timeline: {
				provider_id: "claude",
				items: [
					{ kind: "turn_failure_cause", sequence: 1, client_message_id: "prompt", error: "server_error" },
					{ kind: "status", sequence: 2, state: "turn_failed", reason: "provider_error", client_message_id: "prompt" },
				],
				history_complete: true, latest: 2, latest_failure: { sequence: 2, user_input: "Go" }, pending: [], queued: [],
			} as never,
		}));
		const choose = vi.fn(async () => {});
		const source = hubSessionOrigin({ kind: "hub", hubId: hub!.hubId, hubLabel: hub!.hubLabel, reachable: true, session });
		const screens = createChatOnlyScreens({
			copyText: async () => true, openLink: vi.fn(), holdBack: vi.fn(), agent: () => ({}),
			talking: vi.fn(), approvalGate: vi.fn(),
			asks: {
				listing: () => ({ ...listing, hubs: [{ ...hub!, reachable, sessions: [{ ...session, presentation }] }] }),
				answers: () => ({}), open: vi.fn(), answer: vi.fn(),
				faultChoices: () => ({ of: () => undefined, choose }),
			},
		});
		const page = screens.render({ source, session }, vi.fn());
		document.body.append(page);
		screens.sync({ source, session });
		await vi.waitFor(() => expect(page.querySelector(".agent-chat__failure")).not.toBeNull());
		const says = () => page.querySelector(".agent-chat__failure")?.textContent ?? "";
		expect(says()).toBe("The connection was lost.");
		presentation = { displayState: "waiting" };
		screens.listed();
		expect(says()).toBe("The connection was lost.");
		presentation = { displayState: "waiting", recoveryFault: { cause: "connection_lost", attemptId: "attempt-1" } };
		screens.listed();
		expect(says()).toBe("The connection was lost. Waiting to reach the provider.Go on nowLeave it stopped");
		const [goOn] = page.querySelectorAll<HTMLButtonElement>(".agent-chat__failure button");
		await vi.waitFor(() => expect(goOn?.disabled).toBe(false));
		goOn?.click();
		expect(choose).toHaveBeenCalledExactlyOnceWith(hub!.hubId, "attempt-1", true);
		// A computer that is away vouches for nothing.
		reachable = false;
		screens.listed();
		expect(says()).toBe("The connection was lost.");
		// Dure gave up, or a person left it stopped.
		presentation = { displayState: "error" };
		screens.listed();
		expect(says()).toContain("Turn failed");
		screens.dispose();
		read.mockRestore();
		page.remove();
	});

	it("opens a chat agent that ended with its cloud turn unconfirmed for reading only (#4607)", () => {
		const listing = workFixture(false, Date.now(), RESTING);
		const hub = listing.hubs.find((each) => each.sessions.length > 0)!;
		const drawn = (screens: ReturnType<typeof open>, presentation: NonNullable<HubProbeSession["presentation"]>) => {
			// A chat row is always `ready`: only what it shows says that it ended.
			const session = { ...hub.sessions[0]!, ready: true, lifecycle: "ready", agent_chat: true, presentation };
			const source = hubSessionOrigin({ kind: "hub", hubId: hub.hubId, hubLabel: hub.hubLabel, reachable: true, session });
			const page = screens.render({ source, session }, vi.fn());
			return { composer: page.querySelector(".chat__composer") !== null, closed: page.querySelector(".chat__closed")?.textContent };
		};
		const composer = (presentation: NonNullable<HubProbeSession["presentation"]>) => {
			const screens = open();
			const shown = drawn(screens, presentation);
			screens.dispose();
			return shown;
		};
		// As the hub sends it.
		expect(composer({ displayState: "exited", cloudTurnUnconfirmed: true, removable: true }))
			.toEqual({ composer: false, closed: t("chat.ended") });
		// A message still wakes one that rests, and reaches one that runs.
		for (const takes of [
			{ displayState: "exited", restingSinceMs: 1, cloudTurnUnconfirmed: true },
			{ displayState: "working", cloudTurnUnconfirmed: true },
			{ displayState: "exited" },
		] as const) expect(composer(takes)).toEqual({ composer: true, closed: undefined });
		// Opened again from the list, the chat of an agent that was started again
		// takes messages. One that is stopped while its chat is open keeps what
		// the person typed.
		const screens = open();
		const ended = { displayState: "exited", cloudTurnUnconfirmed: true } as const;
		expect(drawn(screens, ended).composer).toBe(false);
		expect(drawn(screens, { displayState: "working" })).toEqual({ composer: true, closed: undefined });
		expect(drawn(screens, ended).composer).toBe(true);
		screens.dispose();
	});

	it("tells the conversation whether its agent works, each time it is drawn", () => {
		let works = true;
		const screens = open(() => (works ? { works: true } : {}));
		show(screens, "cnv-1");
		const [{ view }] = made.views;
		expect(view.agentWorks).toHaveBeenLastCalledWith(true);
		works = false;
		screens.render(talk("cnv-1"), vi.fn());
		expect(view.agentWorks).toHaveBeenLastCalledWith(false);
	});

	it("updates the open conversation when only the report changes", () => {
		let programReport = "Building";
		const screens = open(() => ({ works: { workingSinceMs: 42, programReport } }));
		show(screens, "cnv-1");
		const [{ view }] = made.views;
		expect(view.agentWorks).toHaveBeenLastCalledWith({ workingSinceMs: 42, programReport });
		programReport = "Testing";
		screens.listed();
		expect(view.agentWorks).toHaveBeenLastCalledWith({ workingSinceMs: 42, programReport });
		screens.dispose();
	});

	it("is let go when it is left", () => {
		const screens = open();
		show(screens, "cnv-1");
		screens.sync(undefined);
		expect(made.views[0]!.view.dispose).toHaveBeenCalledOnce();
	});

	it("goes on when it is left with an answer on its way, and is let go after that", async () => {
		made.sends = true;
		const screens = open();
		show(screens, "cnv-1");
		show(screens, "cnv-2");
		const [first] = made.views;
		expect(first!.view.setVisible).toHaveBeenLastCalledWith(false);
		expect(first!.view.dispose).not.toHaveBeenCalled();
		first!.end();
		await vi.waitFor(() => expect(first!.view.dispose).toHaveBeenCalledOnce());
	});

	it("shows the same one when it is opened again meanwhile", async () => {
		made.sends = true;
		const screens = open();
		show(screens, "cnv-1");
		screens.sync(undefined);
		show(screens, "cnv-1");
		expect(made.views).toHaveLength(1);
		const [only] = made.views;
		expect(only!.view.setVisible).toHaveBeenLastCalledWith(true);
		only!.end();
		await new Promise((resolve) => setTimeout(resolve));
		expect(only!.view.dispose).not.toHaveBeenCalled();
	});

	it("is made again for an answer put back into its field, and ends with the screens", () => {
		made.sends = true;
		const screens = open();
		show(screens, "cnv-1");
		screens.putBack("hub-1", "cnv-1", { text: "B." });
		expect(made.views[0]!.view.dispose).toHaveBeenCalledOnce();
		show(screens, "cnv-1");
		expect(made.views).toHaveLength(2);
		screens.sync(undefined);
		screens.dispose();
		expect(made.views[1]!.view.dispose).toHaveBeenCalledOnce();
	});

	it("tells the question about cloud changes of each list, also between two renders (#4429)", () => {
		const screens = createChatOnlyScreens({
			copyText: async () => true, openLink: vi.fn(), holdBack: vi.fn(), agent: () => ({}),
			talking: vi.fn(), approvalGate: vi.fn(),
			asks: { listing: () => workFixture(false, Date.now()), answers: () => ({}), open: vi.fn(), answer: vi.fn() },
		});
		show(screens, "cnv-1");
		made.follow.mockClear();
		screens.listed();
		expect(made.follow).toHaveBeenLastCalledWith(true);
		screens.sync(talk("cnv-1"), false);
		expect(made.follow).toHaveBeenLastCalledWith(false);
		screens.dispose();
	});

	it("draws again what its agent asks after each render, from the conversation it is (#3113)", () => {
		const card = document.createElement("li");
		made.askCard.mockReturnValue(card);
		const asks = { listing: vi.fn(), answers: () => ({}), open: vi.fn(), answer: vi.fn() };
		const screens = createChatOnlyScreens({
			copyText: async () => true,
			openLink: vi.fn(),
			holdBack: vi.fn(),
			agent: () => ({}),
			talking: vi.fn(),
			approvalGate: vi.fn(),
			asks,
		});
		show(screens, "cnv-1");
		const [made1] = made.views;
		expect(made1!.view.asked).toHaveBeenCalledOnce();
		screens.sync(talk("cnv-1"));
		expect(made1!.view.asked).toHaveBeenCalledTimes(2);
		expect(made1!.asks?.()).toBe(card);
		expect(made.askCard).toHaveBeenCalledWith(asks, talk("cnv-1").talk);
	});

	it("marks Chat and Work timeline reads as personViews only when visibly in front (#5012)", async () => {
		const listing = workFixture(false, Date.now());
		const [hub] = listing.hubs;
		const session = { ...hub!.sessions[0]!, session_id: "chat-1", session_class: "chat_owned", agent_chat: true };
		const read = vi.spyOn(ipc, "hubAgentChatTimeline").mockResolvedValue({
			outcome: "timeline",
			timeline: {
				provider_id: "claude",
				items: [{ kind: "message", sequence: 2, role: "agent", text: "Done." }],
				older: 1,
				history_complete: false,
				latest: 2,
				pending: [],
				queued: [],
			} as never,
		});
		let front = true;
		const source = hubSessionOrigin({ kind: "hub", hubId: hub!.hubId, hubLabel: hub!.hubLabel, reachable: true, session });
		const screens = createChatOnlyScreens({
			copyText: async () => true,
			openLink: vi.fn(),
			holdBack: vi.fn(),
			agent: () => ({}),
			talking: vi.fn(),
			approvalGate: vi.fn(),
			inFront: () => front,
			asks: { listing: () => listing, answers: () => ({}), open: vi.fn(), answer: vi.fn() },
		});
		try {
			const page = screens.render({ source, session }, vi.fn());
			document.body.append(page);
			screens.sync({ source, session }, true);
			await vi.waitFor(() => expect(read).toHaveBeenCalledTimes(1));
			expect(read.mock.calls[0]?.[4]).toBe(true);

			// Paging older history never counts as viewing the newest page.
			const older = page.querySelector<HTMLButtonElement>(".agent-chat__older");
			older?.click();
			await vi.waitFor(() => expect(read).toHaveBeenCalledTimes(2));
			expect(read.mock.calls[1]?.[2]).toBe(1);
			expect(read.mock.calls[1]?.[4]).toBe(false);

			// Covered by a sheet or hidden: personViews is false.
			front = false;
			screens.sync({ source, session }, false);
			screens.sync({ source, session }, true);
			await vi.waitFor(() => expect(read).toHaveBeenCalledTimes(3));
			expect(read.mock.calls[2]?.[4]).toBe(false);

			// Work conversation's cloud-changes read passes true only while shown and in front.
			read.mockClear();
			front = true;
			show(screens, "cnv-1");
			await made.cloudRead?.(hub!.hubId, { boxId: "box", agentId: "chat-1" }, undefined, 10);
			expect(read.mock.calls[0]?.[4]).toBe(true);

			front = false;
			screens.listed();
			expect(made.follow).toHaveBeenLastCalledWith(false);
			await made.cloudRead?.(hub!.hubId, { boxId: "box", agentId: "chat-1" }, undefined, 10);
			expect(read.mock.calls[1]?.[4]).toBe(false);

			front = true;
			screens.sync(talk("cnv-1"), false);
			await made.cloudRead?.(hub!.hubId, { boxId: "box", agentId: "chat-1" }, undefined, 10);
			expect(read.mock.calls[2]?.[4]).toBe(false);
			page.remove();
		} finally {
			screens.dispose();
			read.mockRestore();
		}
	});

	it("marks ended Chat transcript reads as personViews only when in front (#5012)", async () => {
		const listing = workFixture(false, Date.now(), RESTING);
		const hub = listing.hubs.find((each) => each.sessions.some((row) => row.presentation?.restingSinceMs))!;
		const session = { ...hub.sessions.find((row) => row.presentation?.restingSinceMs)!, last_conversation: true };
		const read = vi.spyOn(ipc, "hubConversationTranscript").mockResolvedValue({
			outcome: "transcript",
			provider: "claude",
			conversation_id: "conv-1",
			entries: [],
			history_complete: true,
		});
		const source = hubSessionOrigin({ kind: "hub", hubId: hub.hubId, hubLabel: hub.hubLabel, reachable: true, session });
		for (const front of [true, false]) {
			read.mockClear();
			const screens = createChatOnlyScreens({
				copyText: async () => true,
				openLink: vi.fn(),
				holdBack: vi.fn(),
				agent: () => ({}),
				talking: vi.fn(),
				approvalGate: vi.fn(),
				inFront: () => front,
			});
			screens.render({ source, session }, vi.fn());
			screens.sync({ source, session }, true);
			await vi.waitFor(() => expect(read).toHaveBeenCalledTimes(1));
			expect(read.mock.calls[0]?.[4]).toBe(front);
			screens.dispose();
		}
		read.mockRestore();
	});
});
