// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { type ReactNode, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TeamChannelsMain } from "@/components/team/TeamChannelsMain";
import { TeamChannelsPane } from "@/components/team/TeamChannelsPane";
import { TeamComposer } from "@/components/team/TeamComposer";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import { TeamMessageContent } from "@/components/team/TeamMessageContent";
import { TeamMessageRow } from "@/components/team/TeamMessageRow";
import { currentLang, ensureLangLoaded, setLang, t } from "@/lib/i18n";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import { LINE_STAYS_MS } from "@/lib/team/readingLine";
import {
	conversationKey,
	type TeamChannelsActions,
	type TeamChannelsSnapshot,
	type TeamMessage,
	type TeamOutcome,
	type TeamPrincipal,
} from "@/lib/team/teamModel";
import { letItStand } from "@/test/letItStand";

vi.mock("@/lib/platform/externalOpen", () => ({ openExternalUrl: vi.fn() }));
const writeText = vi.hoisted(() => vi.fn(async (_text: string) => {}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText }));
// jsdom has no layout to window rows by, so the timeline lists every row,
// and says the newest is on screen as `timeline.atEnd` says.
const timeline = vi.hoisted(() => ({ atEnd: true }));
vi.mock("@/components/agents/chat/AgentChatVirtualTimeline", async () => {
	const { useEffect } = await import("react");
	return {
		AgentChatVirtualTimeline: ({
			items,
			onAtEndChange,
		}: {
			items: { key: string; content: ReactNode }[];
			onAtEndChange?: (atEnd: boolean) => void;
		}) => {
			const atEnd = timeline.atEnd;
			useEffect(() => onAtEndChange?.(atEnd), [atEnd, onAtEndChange]);
			return items.map((item) => <div key={item.key}>{item.content}</div>);
		},
	};
});
const said = vi.hoisted(() => vi.fn());
vi.mock("@/lib/team/chatViews", () => ({ chatViewTeller: () => said }));
// jsdom draws nothing: whether the conversation shows is as `layout` says.
const layout = vi.hoisted(() => ({ conversationShown: true }));
vi.mock("@/components/common/useElementShown", () => ({
	useElementShown: () => layout.conversationShown,
}));
// Whether the window has the person's focus is as `focus` says.
const focus = vi.hoisted(() => ({
	focused: true,
	listener: undefined as ((focused: boolean) => void) | undefined,
}));
vi.mock("@/lib/workspace/window/currentWindowFocus", () => ({
	currentWindowIsFocused: () => focus.focused,
	subscribeCurrentWindowFocus: (listener: (focused: boolean) => void) => {
		focus.listener = listener;
		return () => {
			focus.listener = undefined;
		};
	},
}));

afterEach(() => {
	cleanup();
	focus.focused = true;
	vi.clearAllMocks();
	useComposerDrafts.setState(useComposerDrafts.getInitialState(), true);
});

const MINA: TeamPrincipal = { kind: "person", id: "mina", name: "Mina", handle: "mina" };
const RAY: TeamPrincipal = { kind: "person", id: "ray", name: "Ray", handle: "ray" };
const THEO: TeamPrincipal = {
	kind: "agent",
	id: "theo",
	name: "Theo",
	handle: "theo",
	owner: "ray",
	mentionableBy: "owner",
};

const C = conversationKey("o", "c");
const ALL = [
	"message.post",
	"thread.reply",
	"message.edit_own",
	"message.delete_own",
	"reaction.add",
	"mention.person",
	"mention.agent",
];

function snapshot(): TeamChannelsSnapshot {
	return {
		viewer: "mina",
		organizations: [
			{ id: "o", name: "Studio", personal: false, granted: ["conversation.create", "dm.open"] },
		],
		organizationMembers: new Map([["o", ["mina", "ray", "theo"]]]),
		directory: new Map([
			["mina", MINA],
			["ray", RAY],
			["theo", THEO],
		]),
		conversations: new Map([
			[
				"o",
				[
					{
						key: C,
						conversation: { id: "c", kind: "channel", visibility: "open", name: "design", lastSeq: 2 },
						lastReadSeq: 2,
						unread: 0,
						mentions: 0,
						granted: ALL,
					},
				],
			],
		]),
		members: new Map([[C, ["mina", "ray", "theo"]]]),
		messages: new Map([
			[
				C,
				[
					message({ replies: 1 }),
					message({ id: "c:2", seq: 2, threadRoot: 1, author: "ray", body: "a reply" }),
				],
			],
		]),
		milestones: new Map(),
	};
}

const TAKEN = { taken: true } as const;

function actions(): TeamChannelsActions {
	return {
		show: vi.fn(),
		post: vi.fn(async () => TAKEN),
		edit: vi.fn(async () => TAKEN),
		remove: vi.fn(async () => TAKEN),
		react: vi.fn(async () => TAKEN),
		answer: vi.fn(async () => TAKEN),
		markRead: vi.fn(async () => TAKEN),
		readAttachment: vi.fn(async () => ({ mime: "image/png", dataB64: "" })),
		readAttachmentHead: vi.fn(async () => ({ bytes: new Uint8Array(), whole: true })),
		openAttachment: vi.fn(),
		createChannel: vi.fn(async () => ({ taken: true as const, conversation: conversationKey("o", "c-new") })),
		openDirectMessage: vi.fn(async () => ({ taken: true as const, conversation: conversationKey("o", "d") })),
		resetMemory: vi.fn(async () => TAKEN),
		signAgain: vi.fn(async () => ({ taken: true as const, signed: 0 })),
		tryAgain: vi.fn(async () => TAKEN),
		tryAllAgain: vi.fn(async () => TAKEN),
		closeRefused: vi.fn(),
		showMoreMembers: vi.fn(async () => TAKEN),
		showEarlier: vi.fn(async () => ({ taken: true as const, came: false })),
		writeAnyway: vi.fn(),
		takeDown: vi.fn(async () => TAKEN),
	};
}

function withSource(children: ReactNode, given = actions()) {
	render(
		<TeamChannelsProvider source={{ snapshot: snapshot(), actions: given }}>
			{children}
		</TeamChannelsProvider>,
	);
	return given;
}

function message(extra: Partial<TeamMessage> = {}): TeamMessage {
	return {
	id: "c:1",
	conversation: "c",
	seq: 1,
	author: "mina",
	body: "hello",
	mentions: [],
	clientId: "x",
	createdAtMs: 0,
	replies: 0,
	...extra,
	};
}

describe("what the conversation tells every window it shows", () => {
	afterEach(() => {
		timeline.atEnd = true;
		layout.conversationShown = true;
		useChannelsView.setState(useChannelsView.getInitialState(), true);
	});

	it("does not say the newest message is on screen while a side panel takes the conversation's place", () => {
		layout.conversationShown = false;
		withSource(<TeamChannelsMain />);
		act(() => useChannelsView.getState().openPanel({ kind: "thread", conversation: C, root: 1 }));
		expect(said).toHaveBeenLastCalledWith({
			organization: "o",
			conversation: "c",
			latest: false,
			thread: { root: 1, latest: true },
		});
	});

	it("names the conversation, whether its newest message is on screen, and the open thread's", () => {
		withSource(<TeamChannelsMain />);
		expect(said).toHaveBeenLastCalledWith({ organization: "o", conversation: "c", latest: true });
		act(() => useChannelsView.getState().openPanel({ kind: "thread", conversation: C, root: 1 }));
		expect(said).toHaveBeenLastCalledWith({
			organization: "o",
			conversation: "c",
			latest: true,
			thread: { root: 1, latest: true },
		});
		cleanup();
		said.mockClear();
		timeline.atEnd = false;
		withSource(<TeamChannelsMain />);
		expect(said).toHaveBeenLastCalledWith({
			organization: "o",
			conversation: "c",
			latest: false,
			thread: { root: 1, latest: false },
		});
	});
});

describe("what is new in an open conversation (#2970)", () => {
	beforeEach(() => {
		vi.useFakeTimers();
		useChannelsView.setState(useChannelsView.getInitialState(), true);
	});
	afterEach(() => {
		vi.useRealTimers();
		timeline.atEnd = true;
	});

	const newLine = () => screen.queryByText(t("team.timeline.new"));
	/** The snapshot once Ray wrote message `seq` in the open conversation. */
	const arrived = (live: TeamChannelsSnapshot, seq: number): TeamChannelsSnapshot => ({
		...live,
		conversations: new Map(
			[...live.conversations].map(([organization, listed]) => [
				organization,
				listed.map((each) => ({ ...each, conversation: { ...each.conversation, lastSeq: seq } })),
			]),
		),
		messages: new Map([
			[C, [...(live.messages.get(C) ?? []), message({ id: `c:${seq}`, seq, author: "ray", body: `news ${seq}` })]],
		]),
	});
	function opened() {
		const live = snapshot();
		const given = actions();
		const view = (value: TeamChannelsSnapshot) => (
			<TeamChannelsProvider source={{ snapshot: value, actions: given }}>
				<TeamChannelsMain />
			</TeamChannelsProvider>
		);
		const shown = render(view(live));
		return { live, given, show: (value: TeamChannelsSnapshot) => shown.rerender(view(value)) };
	}

	it("puts no line over a message that arrives while the person sees the end, and reads it", () => {
		const { live, given, show } = opened();
		show(arrived(live, 3));
		expect(screen.getByText("news 3")).toBeTruthy();
		expect(newLine()).toBeNull();
		expect(given.markRead).toHaveBeenLastCalledWith(C, 3);
	});

	it("keeps what arrives while the window is behind another unread, with the line over it until the person was back at the end a moment", () => {
		const { live, given, show } = opened();
		act(() => focus.listener?.(false));
		show(arrived(live, 3));
		expect(newLine()).toBeTruthy();
		expect(given.markRead).not.toHaveBeenCalled();
		act(() => focus.listener?.(true));
		expect(given.markRead).toHaveBeenLastCalledWith(C, 3);
		expect(newLine()).toBeTruthy();
		act(() => vi.advanceTimersByTime(LINE_STAYS_MS));
		expect(newLine()).toBeNull();
	});

	it("keeps what arrives while the timeline is scrolled up unread, with the line over it", () => {
		const { live, given, show } = opened();
		timeline.atEnd = false;
		show(live);
		show(arrived(live, 3));
		expect(newLine()).toBeTruthy();
		expect(given.markRead).not.toHaveBeenCalled();
		act(() => vi.advanceTimersByTime(LINE_STAYS_MS));
		expect(newLine()).toBeTruthy();
		timeline.atEnd = true;
		show(arrived(live, 3));
		expect(given.markRead).toHaveBeenLastCalledWith(C, 3);
		act(() => vi.advanceTimersByTime(LINE_STAYS_MS));
		expect(newLine()).toBeNull();
	});

	it("reads a reply that arrives at the end of the thread the person reads, also where the thread hides the conversation", () => {
		layout.conversationShown = false;
		try {
			const { live, given, show } = opened();
			act(() => useChannelsView.getState().openPanel({ kind: "thread", conversation: C, root: 1 }));
			expect(given.markRead).not.toHaveBeenCalled();
			const reply = arrived(live, 3);
			const [, , last] = reply.messages.get(C) ?? [];
			show({ ...reply, messages: new Map([[C, [...(live.messages.get(C) ?? []), { ...last, threadRoot: 1 }]]]) });
			expect(given.markRead).toHaveBeenLastCalledWith(C, 3);
		} finally {
			layout.conversationShown = true;
		}
	});
});

describe("TeamMessageContent", () => {
	it("never interprets a teammate's markup as HTML", () => {
		const { container } = render(
			<TeamMessageContent
				body={'<script>alert(1)</script> <img src=x onerror=alert(1)> [click](javascript:alert(1))'}
				mentions={[]}
				viewer="mina"
			/>,
		);
		expect(container.querySelector("script, img, a")).toBeNull();
		expect(container.textContent).toContain("<script>alert(1)</script>");
		expect(container.textContent).toContain("[click](javascript:alert(1))");
	});

	it("opens a link in the system browser and gives the WebView no href to follow", () => {
		const { container } = render(
			<TeamMessageContent
				body="[spec](https://example.com/spec) and https://example.com/bare"
				mentions={[]}
				viewer="mina"
			/>,
		);
		expect(container.querySelector("[href], a")).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: "spec" }));
		expect(openExternalUrl).toHaveBeenCalledWith("https://example.com/spec");
	});

	it("copies only the fenced command with both kinds of quotes intact", async () => {
		const command = `printf '%s\\n' "hello world"`;
		const body = ["Check how `printf` handles spaces.", "", "```sh", command, "```"].join("\n");
		render(<TeamMessageContent body={body} mentions={[]} viewer="mina" />);
		const button = screen.getByRole("button", { name: t("common.copyCode") });
		await act(async () => {
			fireEvent.click(button);
		});
		expect(writeText).toHaveBeenCalledExactlyOnceWith(command);
	});

	it("draws an agent's headings, list, command, table and rule as Chat does (#3014)", () => {
		const fence = "```";
		const { container } = render(
			<TeamMessageContent
				body={[
					"## Sign-in needed",
					"1. Open Terminal.",
					"2. Paste this:",
					"",
					`${fence}sh`,
					"gh auth login",
					fence,
					"",
					"| Step | State |",
					"| --- | ---: |",
					"| Sign | ~~done~~ <b>waiting</b> |",
					"",
					"---",
					"####### seven",
				].join("\n")}
				mentions={[]}
				viewer="mina"
			/>,
		);
		expect(screen.getByRole("heading", { level: 2, name: "Sign-in needed" })).toBeTruthy();
		expect([...container.querySelectorAll("ol > li")].map((item) => item.textContent)).toEqual([
			"Open Terminal.",
			"Paste this:",
		]);
		expect(container.querySelector("pre code")?.textContent).toBe("gh auth login");
		expect(screen.getByRole("button", { name: t("common.copyCode") })).toBeTruthy();
		expect([...container.querySelectorAll("th")].map((cell) => cell.textContent)).toEqual(["Step", "State"]);
		const state = container.querySelector("td:last-child") as HTMLElement;
		expect(state.style.textAlign).toBe("right");
		expect(state.querySelector(":scope > .prose-cell > del")?.textContent).toBe("done");
		expect(state.querySelector("b")).toBeNull();
		expect(container.querySelector("hr")).not.toBeNull();
		expect(container.querySelector("p:last-child")?.textContent).toBe("####### seven");
	});

	it("draws quotes inside their list items and keeps mentions marked", () => {
		const { container } = render(
			<TeamMessageContent body={"- item\n  > > ask @theo\n- > reply"} mentions={[THEO]} viewer="mina" />,
		);
		const quotes = container.querySelectorAll("ul > li > blockquote");
		expect([...quotes].map((quote) => quote.textContent)).toEqual(["ask @theo", "reply"]);
		expect(quotes[0].querySelector(":scope > blockquote [data-mention]")?.textContent).toBe("@theo");
		expect(quotes[1].querySelector("blockquote")).toBeNull();
		expect(container.textContent).not.toContain(">");
	});

	it("marks a mention only for a principal the message names", () => {
		const { container } = render(
			<TeamMessageContent body="@theo and @ray" mentions={[THEO]} viewer="mina" />,
		);
		const marked = [...container.querySelectorAll("[data-mention]")].map((each) => each.textContent);
		expect(marked).toEqual(["@theo"]);
		expect(container.textContent).toBe("@theo and @ray");
	});
});

describe("TeamComposer", () => {
	it("posts the mention picked from the list, by id, and warns what it will not reach", async () => {
		const given = withSource(
			<TeamComposer conversation={C} granted={ALL} placeholder="Message #design" />,
		);
		const input = screen.getByRole("textbox", { name: "Message #design" }) as HTMLTextAreaElement;
		fireEvent.change(input, { target: { value: "ask @th" } });
		input.setSelectionRange(7, 7);
		fireEvent.select(input);
		expect(screen.getByRole("option", { name: /Theo/ })).toBeTruthy();
		fireEvent.keyDown(input, { key: "Enter" });
		expect(input.value).toBe("ask @theo ");
		expect(
			screen.getByText(t("team.composer.warning.ownerOnly", { agent: "Theo" })),
		).toBeTruthy();
		fireEvent.change(input, { target: { value: "ask @theo now" } });
		await act(async () => {
			fireEvent.keyDown(input, { key: "Enter" });
		});
		expect(given.post).toHaveBeenCalledWith(
			C,
			{ body: "ask @theo now", mentions: ["theo"], files: [] },
			undefined,
		);
		expect(input.value).toBe("");
	});

	it("keeps a refused draft and says why", async () => {
		const given = actions();
		given.post = vi.fn(async () => ({ taken: false as const, notice: { reason: "invalid_body.too_long" } }));
		withSource(<TeamComposer conversation={C} granted={ALL} placeholder="Message #design" />, given);
		const input = screen.getByRole("textbox", { name: "Message #design" }) as HTMLTextAreaElement;
		fireEvent.change(input, { target: { value: "too much" } });
		await act(async () => {
			fireEvent.keyDown(input, { key: "Enter" });
		});
		expect(input.value).toBe("too much");
		expect(screen.getByRole("status").textContent).toContain(t("team.notice.tooLong"));
	});

	it("says how many changes are not sent yet, and sends them all again", async () => {
		const given = actions();
		given.post = vi.fn(async () => ({
			taken: false as const,
			notice: { reason: "too_many_unsent", count: 256 },
		}));
		withSource(<TeamComposer conversation={C} granted={ALL} placeholder="Message #design" />, given);
		const input = screen.getByRole("textbox", { name: "Message #design" }) as HTMLTextAreaElement;
		fireEvent.change(input, { target: { value: "one more" } });
		await act(async () => {
			fireEvent.keyDown(input, { key: "Enter" });
		});
		expect(screen.getByRole("status").textContent).toContain(
			t("team.notice.tooManyUnsent", { count: 256 }),
		);
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: t("team.unsent.tryAllAgain") }));
		});
		expect(given.tryAllAgain).toHaveBeenCalledWith("o");
		expect(screen.queryByRole("status")).toBeNull();
	});

	it("after a try of them all says only what is true of this draft, which was never kept", async () => {
		for (const [left, says] of [[256, true], [12, false]] as const) {
			const given = actions();
			given.post = vi.fn(async () => ({ taken: false as const, notice: { reason: "too_many_unsent", count: 256 } }));
			given.tryAllAgain = vi.fn(async () => ({ taken: false as const, notice: { reason: "not_sent", count: left } }));
			withSource(<TeamComposer conversation={C} granted={ALL} placeholder="Message #design" />, given);
			const input = screen.getByRole("textbox", { name: "Message #design" }) as HTMLTextAreaElement;
			fireEvent.change(input, { target: { value: "one more" } });
			await act(async () => {
				fireEvent.keyDown(input, { key: "Enter" });
			});
			await act(async () => {
				fireEvent.click(screen.getByRole("button", { name: t("team.unsent.tryAllAgain") }));
			});
			expect(screen.queryByText(t("team.notice.notSent"))).toBeNull();
			expect(!!screen.queryByText(t("team.notice.tooManyUnsent", { count: 256 })), String(left)).toBe(says);
			expect(input.value).toBe("one more");
			cleanup();
		}
	});

	it("says the conversation is read-only when writing is not granted", () => {
		withSource(<TeamComposer conversation={C} granted={[]} placeholder="Message #design" />);
		expect(screen.getByText(t("team.composer.readOnly"))).toBeTruthy();
		expect(screen.queryByRole("textbox")).toBeNull();
	});
});

describe("TeamMessageRow", () => {
	const row = (value: TeamMessage, granted = ALL) => (
		<TeamMessageRow
				conversation={C}
			message={value}
			grouped={false}
			granted={granted}
			inThread={false}
			onOpenThread={vi.fn()}
		/>
	);

	it.each([
		["en", true, "npm token: given, once", "npm token: Given once"],
		["en", false, "npm token: not given", "npm token: Declined"],
		["en", undefined, "npm token: given, once", "npm token: given, once"],
		["ko", true, "npm token: given, once", "npm token: 한 번 줬습니다"],
		["ko", false, "npm token: not given", "npm token: 거절했습니다"],
		["ko", undefined, "npm token: given, once", "npm token: given, once"],
	] as const)("shows and copies the secret reply in %s (given: %s)", async (lang, given, body, expected) => {
		const previous = currentLang();
		await ensureLangLoaded(lang);
		setLang(lang);
		try {
			const reply = message({
				id: "c:2", seq: 2, body,
				answers: given === undefined ? { seq: 1 } : { seq: 1, value: { kind: "secret", given } },
			});
			// Works even when the answered question is on an earlier page.
			const source = { snapshot: { ...snapshot(), messages: new Map([[C, [reply]]]) }, actions: actions() };
			render(<TeamChannelsProvider source={source}>{row(reply)}</TeamChannelsProvider>);
			expect(screen.getByText(expected)).toBeTruthy();
			await act(async () => fireEvent.click(screen.getByRole("button", { name: t("common.copy") })));
			expect(writeText).toHaveBeenCalledExactlyOnceWith(expected);
		} finally {
			setLang(previous);
		}
	});

	const rays = (extra: Partial<TeamMessage> = {}) => message({ id: "c:3", seq: 3, author: "ray", body: "spam", ...extra });

	/** A row of Ray's channel message, read by an owner. */
	function ownersView(given: TeamChannelsActions, value = rays()) {
		const viewer = snapshot();
		const organization = viewer.organizations[0];
		return (
			<TeamChannelsProvider
				source={{
					snapshot: {
						...viewer,
						organizations: [
							{
								...organization,
								granted: [...organization.granted, "organization.manage", "conversation.moderate"],
							},
						],
					},
					actions: given,
				}}
			>
				{row(value, ALL)}
			</TeamChannelsProvider>
		);
	}

	function ownersRow(given = actions()) {
		render(ownersView(given));
		return given;
	}

	it("lets an owner take someone else's message down, named as the system's prompt will", async () => {
		const given = ownersRow();
		fireEvent.click(screen.getByRole("button", { name: t("team.message.takeDown") }));
		const question = t("team.message.takeDownPerson", {
			person: "Ray",
			handle: "ray",
			channel: "design",
			workspace: "Studio",
		});
		expect(screen.getByText(question)).toBeTruthy();
		expect(given.takeDown).not.toHaveBeenCalled();
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: t("team.message.takeDownConfirm") }));
		});
		expect(given.takeDown).toHaveBeenCalledWith(C, 3);
		expect(screen.queryByText(question)).toBeNull();
	});

	it("reads a take-down that finds the message already gone as done, not as a failure", async () => {
		const given = actions();
		given.takeDown = vi.fn(
			async (): Promise<TeamOutcome> => ({ taken: false, notice: { reason: "not_signed" } }),
		);
		ownersRow(given);
		fireEvent.click(screen.getByRole("button", { name: t("team.message.takeDown") }));
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: t("team.message.takeDownConfirm") }));
		});
		expect(screen.getByText(t("team.notice.alreadyTakenDown"))).toBeTruthy();
	});

	it("keeps focus on the row once the message taken down shows as removed, whichever comes first", async () => {
		const removed = rays({ body: "", deletedAtMs: 5, shownAs: "removed" });
		const article = () => screen.getByRole("article", { name: t("team.message.removed") });
		// The answer first, then the watch.
		const given = actions();
		const { rerender } = render(ownersView(given));
		fireEvent.click(screen.getByRole("button", { name: t("team.message.takeDown") }));
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: t("team.message.takeDownConfirm") }));
		});
		const row = document.activeElement;
		expect(row?.tagName).toBe("ARTICLE");
		rerender(ownersView(given, removed));
		expect(document.activeElement).toBe(article());
		expect(article()).toBe(row);
		cleanup();
		// The watch first, while the answer is on its way.
		let answer: (outcome: TeamOutcome) => void = () => {};
		const waiting = actions();
		waiting.takeDown = vi.fn(() => new Promise<TeamOutcome>((resolve) => (answer = resolve)));
		const later = render(ownersView(waiting));
		fireEvent.click(screen.getByRole("button", { name: t("team.message.takeDown") }));
		fireEvent.click(screen.getByRole("button", { name: t("team.message.takeDownConfirm") }));
		later.rerender(ownersView(waiting, removed));
		await act(async () => answer({ taken: true }));
		expect(document.activeElement).toBe(article());
	});

	it("offers no take-down to someone who is not an owner", () => {
		// A member of the channel, without the organization's moderation.
		withSource(row(message({ id: "c:3", seq: 3, author: "ray" }), ALL));
		expect(screen.queryByRole("button", { name: t("team.message.takeDown") })).toBeNull();
	});

	it("keeps a refused edit's text, says why, and returns focus to Edit when done", async () => {
		const given = actions();
		given.edit = vi.fn(async () => ({ taken: false as const, notice: { reason: "denied" } }));
		withSource(row(message()), given);
		fireEvent.click(screen.getByRole("button", { name: t("team.message.edit") }));
		const field = screen.getByRole("textbox", { name: t("team.message.editLabel") }) as HTMLTextAreaElement;
		fireEvent.change(field, { target: { value: "hello, edited" } });
		await act(async () => {
			fireEvent.keyDown(field, { key: "Enter" });
		});
		expect(given.edit).toHaveBeenCalledWith(C, 1, "hello, edited");
		expect(field.value).toBe("hello, edited");
		expect(screen.getByRole("status").textContent).toContain(t("team.notice.denied"));
		fireEvent.keyDown(field, { key: "Escape" });
		expect(document.activeElement).toBe(screen.getByRole("button", { name: t("team.message.edit") }));
	});

	it("moves no focus when an edit the person already left is taken later", async () => {
		let answer: (outcome: TeamOutcome) => void = () => {};
		const given = actions();
		given.edit = vi.fn(() => new Promise<TeamOutcome>((resolve) => (answer = resolve)));
		const view = (value: TeamMessage) => (
			<TeamChannelsProvider source={{ snapshot: snapshot(), actions: given }}>
				{row(value)}
				<input aria-label="elsewhere" />
			</TeamChannelsProvider>
		);
		const { rerender } = render(view(message()));
		fireEvent.click(screen.getByRole("button", { name: t("team.message.edit") }));
		const field = screen.getByRole("textbox", { name: t("team.message.editLabel") });
		fireEvent.change(field, { target: { value: "hello again" } });
		fireEvent.keyDown(field, { key: "Enter" });
		fireEvent.keyDown(field, { key: "Escape" });
		await act(async () => answer({ taken: true }));
		const elsewhere = screen.getByRole("textbox", { name: "elsewhere" });
		elsewhere.focus();
		rerender(view(message({ body: "", deletedAtMs: 5 })));
		expect(document.activeElement).toBe(elsewhere);
	});

	it("confirms a delete of one's own message in the row", async () => {
		const given = withSource(row(message()));
		fireEvent.click(screen.getByRole("button", { name: t("team.message.delete") }));
		expect(screen.getByText(t("team.message.deleteQuestion"))).toBeTruthy();
		expect(given.remove).not.toHaveBeenCalled();
		await act(async () => {
			const deletes = screen.getAllByRole("button", { name: t("team.message.delete") });
			fireEvent.click(deletes[deletes.length - 1] as HTMLElement);
		});
		expect(given.remove).toHaveBeenCalledWith(C, 1);
	});

	it("offers no edit or delete on someone else's message, and nothing ungranted", () => {
		withSource(row(message({ author: "ray" })));
		expect(screen.queryByRole("button", { name: t("team.message.edit") })).toBeNull();
		expect(screen.queryByRole("button", { name: t("team.message.delete") })).toBeNull();
		cleanup();
		withSource(row(message(), []));
		expect(screen.queryByRole("button", { name: t("team.message.reply") })).toBeNull();
		expect(screen.queryByRole("button", { name: t("team.message.edit") })).toBeNull();
	});

	it("keeps a deleted message's place as one line", () => {
		withSource(row(message({ body: "", deletedAtMs: 1 })));
		expect(screen.getByText(t("team.message.deleted"))).toBeTruthy();
	});

	it("shows a message the host says was removed as one line naming no one, with nothing to do", () => {
		withSource(
			row(message({ id: "c:3", seq: 3, author: "ray", body: "", deletedAtMs: 1, shownAs: "removed" }), [
				...ALL,
				"message.moderate",
			]),
		);
		expect(screen.getByText(t("team.message.removed"))).toBeTruthy();
		expect(screen.queryByText("Ray")).toBeNull();
		expect(screen.queryByText(t("team.message.deleted"))).toBeNull();
		expect(screen.queryAllByRole("button")).toEqual([]);
	});
});

function HostHolder({ given, initial }: { given: TeamChannelsActions; initial: TeamChannelsSnapshot }) {
	const [shown, setShown] = useState(initial);
	vi.mocked(given.writeAnyway).mockImplementation((conversation) =>
		setShown((before) => ({
			...before,
			conversations: new Map([
				[
					"o",
					(before.conversations.get("o") ?? []).map((each) =>
						each.key === conversation ? { ...each, placeNotice: "told" as const } : each,
					),
				],
			]),
		})),
	);
	return (
		<TeamChannelsProvider source={{ snapshot: shown, actions: given }}>
			<TeamChannelsMain />
		</TeamChannelsProvider>
	);
}

function MemoryHolder() {
	const viewer = snapshot();
	const [shown, setShown] = useState<TeamChannelsSnapshot>({
		...viewer,
		organizations: [{ ...viewer.organizations[0], memoryBroken: { prompt: false } }],
	});
	const given = actions();
	given.resetMemory = vi.fn(async (): Promise<TeamOutcome> => {
		setShown((before) => ({ ...before, organizations: viewer.organizations }));
		return TAKEN;
	});
	return (
		<TeamChannelsProvider source={{ snapshot: shown, actions: given }}>
			<TeamChannelsMain />
		</TeamChannelsProvider>
	);
}

describe("the Channels view", () => {
	beforeEach(() => {
		useChannelsView.setState(useChannelsView.getInitialState(), true);
	});

	it("offers no reply under a message the host says was removed", () => {
		const live = snapshot();
		const view = (value: TeamChannelsSnapshot) => (
			<TeamChannelsProvider source={{ snapshot: value, actions: actions() }}>
				<TeamChannelsMain />
			</TeamChannelsProvider>
		);
		const { rerender } = render(view(live));
		fireEvent.click(screen.getByRole("button", { name: new RegExp(t("team.thread.replies.one")) }));
		const reply = () => screen.queryByRole("textbox", { name: t("team.composer.replyPlaceholder") });
		expect(reply()).toBeTruthy();
		const messages = (live.messages.get(C) ?? []).map((each) =>
			each.seq === 1 ? { ...each, body: "", deletedAtMs: 5, shownAs: "removed" as const } : each,
		);
		rerender(view({ ...live, messages: new Map([[C, messages]]) }));
		expect(screen.getByRole("heading", { name: t("team.thread.title") })).toBeTruthy();
		expect(reply()).toBeNull();
	});

	it("counts the members the host listed, with a plus and Show more in their list while it has more", async () => {
		const live = snapshot();
		const asked = actions();
		const view = (value: TeamChannelsSnapshot) => (
			<TeamChannelsProvider source={{ snapshot: value, actions: asked }}>
				<TeamChannelsMain />
			</TeamChannelsProvider>
		);
		const { rerender } = render(view({ ...live, moreMembers: new Set([C]) }));
		fireEvent.click(screen.getByRole("button", { name: t("team.members.show", { count: "3+" }) }));
		const showMore = () => screen.queryByRole<HTMLButtonElement>("button", { name: t("team.members.showMore") });
		expect(showMore()).toBeTruthy();
		expect(screen.queryByText(t("team.members.more"))).toBeNull();
		// Refused, it says why and can be asked again.
		vi.mocked(asked.showMoreMembers).mockResolvedValueOnce({ taken: false, notice: { reason: "unavailable" } });
		showMore()?.focus();
		await act(async () => showMore()?.click());
		expect(asked.showMoreMembers).toHaveBeenCalledWith(C);
		expect(screen.getByRole("status").textContent).toContain(t("team.notice.unavailable"));
		// While a page is on its way it keeps focus, and asks once.
		let arrive: (outcome: TeamOutcome) => void = () => {};
		vi.mocked(asked.showMoreMembers).mockClear();
		vi.mocked(asked.showMoreMembers).mockReturnValueOnce(
			new Promise((resolve) => {
				arrive = resolve;
			}),
		);
		await act(async () => showMore()?.click());
		expect(showMore()?.getAttribute("aria-busy")).toBe("true");
		expect(showMore()?.disabled).toBe(false);
		await act(async () => showMore()?.click());
		expect(asked.showMoreMembers).toHaveBeenCalledTimes(1);
		await act(async () => arrive({ taken: true }));
		expect(showMore()?.getAttribute("aria-busy")).toBe("false");
		expect(document.activeElement).toBe(showMore());
		expect(screen.queryByRole("status")).toBeNull();
		// All there: no more to show, and focus stays in the list it left.
		rerender(view(live));
		expect(screen.getByRole("button", { name: t("team.members.show", { count: "3" }) })).toBeTruthy();
		expect(showMore()).toBeNull();
		expect(screen.getByRole("complementary", { name: t("team.members.title") }).contains(document.activeElement)).toBe(true);
		expect(screen.queryByText(t("team.members.more"))).toBeNull();
		// Someone the list can't name is not counted, and is said to be there.
		rerender(view({ ...live, members: new Map([[C, ["mina", "ray", "theo", "zed"]]]) }));
		expect(screen.getByRole("button", { name: t("team.members.show", { count: "3+" }) })).toBeTruthy();
		expect(screen.getByText(t("team.members.more"))).toBeTruthy();
	});

	it("leaves focus where the person took it while the last members were on their way", async () => {
		const live = snapshot();
		const asked = actions();
		const view = (value: TeamChannelsSnapshot) => (
			<TeamChannelsProvider source={{ snapshot: value, actions: asked }}>
				<TeamChannelsMain />
			</TeamChannelsProvider>
		);
		const { rerender } = render(view({ ...live, moreMembers: new Set([C]) }));
		fireEvent.click(screen.getByRole("button", { name: t("team.members.show", { count: "3+" }) }));
		await act(async () => screen.getByRole("button", { name: t("team.members.showMore") }).click());
		const composer = screen.getByRole("textbox");
		composer.focus();
		rerender(view(live));
		expect(screen.queryByRole("button", { name: t("team.members.showMore") })).toBeNull();
		expect(document.activeElement).toBe(composer);
	});

	it("shows no id anywhere until the people load: a bar for each name, then the names", () => {
		const base = snapshot();
		const [design] = base.conversations.get("o") ?? [];
		const said = [
			message({
				author: "prn-ray",
				onBehalfOf: ["prn-mina"],
				replies: 1,
				reactions: [{ emoji: "👍", by: ["prn-ray", "prn-mina"] }],
				notDelivered: [{ agent: "prn-theo", reason: "paused" }],
			}),
			message({ id: "c:2", seq: 2, threadRoot: 1, author: "prn-theo", body: "a reply" }),
		];
		const before: TeamChannelsSnapshot = {
			...base,
			viewer: "prn-mina",
			organizationMembers: new Map([["o", []]]),
			directory: new Map(),
			conversations: new Map([
				[
					"o",
					[
						design,
						{
							...design,
							key: conversationKey("o", "d"),
							conversation: { id: "d", kind: "dm", visibility: "private", parties: ["prn-mina", "prn-ray"], lastSeq: 0 },
						},
					],
				],
			]),
			members: new Map([[C, ["prn-mina", "prn-ray", "prn-theo"]]]),
			messages: new Map([[C, said]]),
			milestones: new Map([
				[
					C,
					[
						{
							id: "m",
							agent: "prn-theo",
							kind: "turn.started",
							atMs: 1,
							evidence: "observed",
							conversation: "c",
							fields: {},
						},
					],
				],
			]),
		};
		const view = (value: TeamChannelsSnapshot) => (
			<TeamChannelsProvider source={{ snapshot: value, actions: actions() }}>
				<TeamChannelsPane />
				<TeamChannelsMain />
			</TeamChannelsProvider>
		);
		const { container, rerender } = render(view(before));
		const bars = () => container.querySelectorAll("[data-slot='team-name-unknown']").length;
		const everywhere = () => document.body.innerHTML;
		expect(everywhere()).not.toContain("prn-");
		expect(bars()).toBeGreaterThan(1);
		// No mark stands for a person nobody knows yet.
		expect(container.textContent).not.toContain("?");
		fireEvent.click(screen.getByRole("button", { name: t("team.members.title") }));
		expect(everywhere()).not.toContain("prn-");
		// A direct conversation, its title the other's name.
		act(() => useChannelsView.getState().selectConversation(conversationKey("o", "d")));
		expect(everywhere()).not.toContain("prn-");
		const placeholder = () => screen.getByRole("textbox").getAttribute("placeholder");
		expect(placeholder()).toBe(t("team.composer.placeholderUnnamed"));
		const named = { ...MINA, id: "prn-mina" };
		const people = [named, { ...RAY, id: "prn-ray" }, { ...THEO, id: "prn-theo", owner: "prn-ray" }] as TeamPrincipal[];
		rerender(
			view({
				...before,
				organizationMembers: new Map([["o", people.map((each) => each.id)]]),
				directory: new Map(people.map((each) => [each.id, each])),
			}),
		);
		expect(bars()).toBe(0);
		expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Ray");
		expect(placeholder()).toBe(t("team.composer.placeholder", { name: "Ray" }));
		expect(everywhere()).not.toContain(t("team.someone"));
		act(() => useChannelsView.getState().selectConversation(C));
	});

	it("gives no member count, and nothing to show more of, until the people load", () => {
		const live = snapshot();
		const view = (value: TeamChannelsSnapshot) => (
			<TeamChannelsProvider source={{ snapshot: value, actions: actions() }}>
				<TeamChannelsMain />
			</TeamChannelsProvider>
		);
		const { rerender } = render(view({ ...live, members: new Map() }));
		const control = () => screen.getByRole("button", { name: t("team.members.title") });
		expect(control().textContent).toBe("");
		const before = { ...live, directory: new Map(), organizationMembers: new Map([["o", []]]) };
		rerender(view({ ...before, moreMembers: new Set([C]) }));
		expect(control().textContent).toBe("");
		fireEvent.click(control());
		expect(screen.queryByRole("button", { name: t("team.members.showMore") })).toBeNull();
		expect(screen.queryByText(t("team.members.more"))).toBeNull();
		rerender(view({ ...live, moreMembers: new Set([C]) }));
		expect(screen.getByRole("button", { name: t("team.members.show", { count: "3+" }) })).toBeTruthy();
	});

	it("says there are members it can't name, or offers the next page, where it can name none of them", () => {
		const live = { ...snapshot(), members: new Map([[C, ["zed"]]]) };
		const view = (value: TeamChannelsSnapshot) => (
			<TeamChannelsProvider source={{ snapshot: value, actions: actions() }}>
				<TeamChannelsMain />
			</TeamChannelsProvider>
		);
		const { rerender } = render(view(live));
		const control = screen.getByRole("button", { name: t("team.members.title") });
		expect(control.textContent).toBe("");
		fireEvent.click(control);
		expect(screen.getByText(t("team.members.more"))).toBeTruthy();
		rerender(view({ ...live, moreMembers: new Set([C]) }));
		expect(screen.getByRole("button", { name: t("team.members.showMore") })).toBeTruthy();
		expect(screen.queryByText(t("team.members.more"))).toBeNull();
	});

	it("heads the people among a channel's members only while agents are listed too", () => {
		const live = snapshot();
		const view = (value: TeamChannelsSnapshot) => (
			<TeamChannelsProvider source={{ snapshot: value, actions: actions() }}>
				<TeamChannelsMain />
			</TeamChannelsProvider>
		);
		const { rerender } = render(view(live));
		fireEvent.click(screen.getByRole("button", { name: t("team.members.show", { count: "3" }) }));
		const heading = (name: string) => screen.queryByRole("heading", { name });
		expect(heading(t("team.members.people"))).toBeTruthy();
		expect(heading(t("team.members.agents"))).toBeTruthy();
		rerender(view({ ...live, members: new Map([[C, ["mina", "ray"]]]) }));
		expect(heading(t("team.members.people"))).toBeNull();
		expect(heading(t("team.members.agents"))).toBeNull();
		expect(screen.getByText(t("team.members.you"))).toBeTruthy();
	});

	it("moves focus into a thread when it opens and back to its opener when it closes", () => {
		withSource(<TeamChannelsMain />);
		const opener = screen.getByRole("button", { name: new RegExp(t("team.thread.replies.one")) });
		fireEvent.click(opener);
		expect(document.activeElement).toBe(screen.getByRole("heading", { name: t("team.thread.title") }));
		fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
		expect(document.activeElement).toBe(opener);
	});

	it("creates a channel as the core's command, with a name, a visibility and a client id", async () => {
		const given = withSource(<TeamChannelsPane />);
		fireEvent.click(screen.getByRole("button", { name: t("team.sidebar.createChannel") }));
		const name = screen.getByRole("textbox", { name: t("team.sidebar.channelName") });
		fireEvent.change(name, { target: { value: "launch" } });
		const lock = screen.getByRole("button", { name: t("team.sidebar.privateChannel") });
		expect(lock.getAttribute("aria-pressed")).toBe("false");
		fireEvent.click(lock);
		expect(lock.getAttribute("aria-pressed")).toBe("true");
		await act(async () => {
			fireEvent.submit(name);
		});
		expect(given.createChannel).toHaveBeenCalledWith("o", {
			name: "launch",
			visibility: "private",
			clientId: expect.any(String),
		});
		expect(useChannelsView.getState().awaited).toEqual({ organization: "o", conversation: conversationKey("o", "c-new") });
	});

	it("offers to start a channel or a direct message only where the organization grants it", () => {
		const viewer = snapshot();
		render(
			<TeamChannelsProvider
				source={{
					snapshot: {
						...viewer,
						organizations: [{ ...viewer.organizations[0], granted: ["organization.read"] }],
					},
					actions: actions(),
				}}
			>
				<TeamChannelsPane />
			</TeamChannelsProvider>,
		);
		expect(screen.queryByRole("button", { name: t("team.sidebar.createChannel") })).toBeNull();
		expect(screen.queryByRole("button", { name: t("team.sidebar.startDirectMessage") })).toBeNull();
	});
	function withBrokenMemory(prompt: boolean, given = actions()) {
		const viewer = snapshot();
		render(
			<TeamChannelsProvider
				source={{
					snapshot: {
						...viewer,
						organizations: [{ ...viewer.organizations[0], memoryBroken: { prompt } }],
					},
					actions: given,
				}}
			>
				<TeamChannelsMain />
			</TeamChannelsProvider>,
		);
		return given;
	}

	it("keeps a draft, and sends an answer, in the workspace it was written in, though another has that conversation's id", async () => {
		const given = actions();
		const base = snapshot();
		const other = conversationKey("o2", "c");
		const asked = message({
			id: "c:3",
			seq: 3,
			author: "theo",
			ask: {
				state: "open",
				response: { kind: "select", minSelections: 1, maxSelections: 1, options: [{ id: "a", label: "This one" }] },
			},
		});
		const [design] = base.conversations.get("o") ?? [];
		render(
			<TeamChannelsProvider
				source={{
					snapshot: {
						...base,
						organizations: [...base.organizations, { ...base.organizations[0], id: "o2", name: "Cove" }],
						conversations: new Map([
							["o", [design]],
							["o2", [{ ...design, key: other }]],
						]),
						members: new Map([
							[C, ["mina", "theo"]],
							[other, ["mina", "theo"]],
						]),
						messages: new Map([
							[C, [message(), asked]],
							[other, [message(), asked]],
						]),
					},
					actions: given,
				}}
			>
				<TeamChannelsMain />
			</TeamChannelsProvider>,
		);
		const field = () =>
			screen.getByPlaceholderText(t("team.composer.placeholder", { name: "#design" })) as HTMLTextAreaElement;
		const answer = () => fireEvent.click(screen.getByRole("button", { name: "This one" }));
		const select = (organization: string) =>
			act(() => useChannelsView.getState().selectOrganization(organization));
		try {
			select("o");
			fireEvent.change(field(), { target: { value: "for the studio" } });
			await letItStand();
			await act(async () => answer());
			expect(given.answer).toHaveBeenLastCalledWith(C, 3, expect.anything());
			select("o2");
			expect(field().value).toBe("");
			await letItStand();
			await act(async () => answer());
			expect(given.answer).toHaveBeenLastCalledWith(other, 3, expect.anything());
			fireEvent.change(field(), { target: { value: "for the cove" } });
			await act(async () => {
				fireEvent.keyDown(field(), { key: "Enter" });
			});
			expect(given.post).toHaveBeenCalledWith(other, expect.objectContaining({ body: "for the cove" }), undefined);
		} finally {
			act(() => useChannelsView.setState(useChannelsView.getInitialState(), true));
		}
	});

	type Organization = TeamChannelsSnapshot["organizations"][number];
	type Listed = NonNullable<ReturnType<TeamChannelsSnapshot["conversations"]["get"]>>[number];
	/** The channel as a source holds it, with what its host shows otherwise:
	 * writing there anyway is the source's to remember. */
	function withHostShowing({
		organization = {},
		listed = {},
		owner,
		missing,
	}: {
		organization?: Partial<Organization>;
		listed?: Partial<Listed>;
		owner?: true;
		missing?: TeamChannelsSnapshot["missing"];
	}) {
		const given = actions();
		const viewer = snapshot();
		const initial: TeamChannelsSnapshot = {
			...viewer,
			organizations: [{ ...viewer.organizations[0], ...organization, ...(owner ? { owner } : {}) }],
			conversations: new Map([["o", (viewer.conversations.get("o") ?? []).map((each) => ({ ...each, ...listed }))]]),
			...(missing ? { missing } : {}),
		};
		render(<HostHolder given={given} initial={initial} />);
		return given;
	}
	const said = () => screen.queryAllByRole("status").map((each) => each.textContent?.replace(t("team.host.writeAnyway"), ""));
	const composer = () => screen.queryByPlaceholderText(t("team.composer.placeholder", { name: "#design" }));

	it("closes the composer where others may read what is written, until the person writes anyway", () => {
		const given = withHostShowing({ listed: { placeNotice: "closed" } });
		// What was said still shows, as it was, and can't be added to or changed.
		expect(screen.getByText("hello")).toBeTruthy();
		expect(composer()).toBeNull();
		expect(screen.queryByRole("button", { name: t("team.message.edit") })).toBeNull();
		expect(said()).toEqual([t("team.host.placeClosed")]);

		fireEvent.click(screen.getByRole("button", { name: t("team.host.writeAnyway") }));
		expect(given.writeAnyway).toHaveBeenCalledWith(C);
		expect(document.activeElement).toBe(composer());
		expect(said()).toEqual([t("team.host.placeTells")]);
	});

	it("keeps the draft behind a composer that closes, and resends nothing meanwhile", () => {
		const viewer = snapshot();
		const shown = (notice?: "closed") => (
			<TeamChannelsProvider
				source={{
					snapshot: {
						...viewer,
						conversations: new Map([
							["o", (viewer.conversations.get("o") ?? []).map((each) => ({ ...each, placeNotice: notice }))],
						]),
						unsent: new Map([[C, [{ change: "post" as const, message: "kept-1", body: "not sent" }]]]),
					},
					actions: actions(),
				}}
			>
				<TeamChannelsMain />
			</TeamChannelsProvider>
		);
		const { rerender } = render(shown());
		const typed = composer();
		if (!typed) throw new Error("no composer");
		act(() => typed.focus());
		fireEvent.change(typed, { target: { value: "half a thought" } });
		expect(screen.getByRole("button", { name: t("team.unsent.tryAgain") })).toBeTruthy();

		rerender(shown("closed"));
		expect(composer()).toBeNull();
		// It still says that it did not go out.
		expect(screen.getByText("not sent")).toBeTruthy();
		expect(screen.queryByRole("button", { name: t("team.unsent.tryAgain") })).toBeNull();

		rerender(shown());
		const back = composer() as HTMLTextAreaElement;
		expect(back.value).toBe("half a thought");
		// Another field now: the person goes on where the words end.
		act(() => back.focus());
		expect(back.selectionStart).toBe("half a thought".length);
	});

	it("sends no answer and no edit from a closed conversation, and keeps the edit", () => {
		const given = actions();
		const viewer = snapshot();
		const asked: TeamMessage = message({
			id: "c:3",
			seq: 3,
			author: "theo",
			body: "Which one?",
			ask: {
				state: "open",
				response: { kind: "select", minSelections: 1, maxSelections: 1, options: [{ id: "a", label: "This one" }] },
			},
		});
		const shown = (notice?: "closed") => (
			<TeamChannelsProvider
				source={{
					snapshot: {
						...viewer,
						messages: new Map([[C, [message(), asked]]]),
						conversations: new Map([
							["o", (viewer.conversations.get("o") ?? []).map((each) => ({ ...each, placeNotice: notice }))],
						]),
					},
					actions: given,
				}}
			>
				<TeamChannelsMain />
			</TeamChannelsProvider>
		);
		const { rerender } = render(shown());
		const option = () => screen.getByRole("button", { name: "This one" }) as HTMLButtonElement;
		expect(option().disabled).toBe(false);
		fireEvent.click(screen.getByRole("button", { name: t("team.message.edit") }));
		const edit = () => screen.getByRole("textbox", { name: t("team.message.editLabel") }) as HTMLTextAreaElement;
		fireEvent.change(edit(), { target: { value: "hello, again" } });

		rerender(shown("closed"));
		expect(option().disabled).toBe(true);
		fireEvent.keyDown(edit(), { key: "Enter" });
		expect(given.edit).not.toHaveBeenCalled();
		expect(edit().value).toBe("hello, again");

		rerender(shown());
		fireEvent.keyDown(edit(), { key: "Enter" });
		expect(given.edit).toHaveBeenCalledWith(C, 1, "hello, again");
	});

	it("offers no deletion that would send a kept edit first from a closed conversation", () => {
		const viewer = snapshot();
		const shown = (notice?: "closed", change?: "edit") => (
			<TeamChannelsProvider
				source={{
					snapshot: {
						...viewer,
						conversations: new Map([
							["o", (viewer.conversations.get("o") ?? []).map((each) => ({ ...each, placeNotice: notice }))],
						]),
						...(change ? { unsent: new Map([[C, [{ change, message: message().clientId, body: "kept" }]]]) } : {}),
					},
					actions: actions(),
				}}
			>
				<TeamChannelsMain />
			</TeamChannelsProvider>
		);
		const remove = () => screen.queryByRole("button", { name: t("team.message.delete") });
		const { rerender } = render(shown("closed"));
		expect(remove()).toBeTruthy();
		rerender(shown(undefined, "edit"));
		const asked = remove();
		if (!asked) throw new Error("no way to delete");
		// Asked already when it closes: there is nothing to confirm any more.
		fireEvent.click(asked);
		expect(screen.getByRole("alertdialog")).toBeTruthy();
		rerender(shown("closed", "edit"));
		expect(screen.queryByRole("alertdialog")).toBeNull();
		expect(remove()).toBeNull();
		// The row is as it was before it asked: its other controls are there,
		// focus is on it, and the question does not come back by itself.
		expect(screen.getAllByRole("button", { name: t("team.message.react") }).length).toBeGreaterThan(0);
		expect(document.activeElement?.closest("[data-slot=team-message]")).toBeTruthy();
		rerender(shown(undefined, "edit"));
		expect(screen.queryByRole("alertdialog")).toBeNull();
		expect(remove()).toBeTruthy();
		// Elsewhere when it closes: focus stays where the person went on.
		fireEvent.click(remove() ?? document.body);
		const elsewhere = document.body.appendChild(document.createElement("input"));
		elsewhere.focus();
		rerender(shown("closed", "edit"));
		expect(screen.queryByRole("alertdialog")).toBeNull();
		expect(document.activeElement).toBe(elsewhere);
		elsewhere.remove();
	});

	it("closes an open thread's composer with the conversation's", () => {
		withHostShowing({ listed: { placeNotice: "closed" } });
		fireEvent.click(screen.getByRole("button", { name: new RegExp(t("team.thread.replies.one")) }));
		expect(screen.queryByPlaceholderText(t("team.composer.replyPlaceholder"))).toBeNull();
		const [anyway] = screen.getAllByRole("button", { name: t("team.host.writeAnyway") }).slice(-1);
		fireEvent.click(anyway);
		expect(document.activeElement).toBe(screen.getByPlaceholderText(t("team.composer.replyPlaceholder")));
	});

	it("leaves an open channel's composer open under a line that says it", () => {
		withHostShowing({ listed: { placeNotice: "told" } });
		expect(composer()).toBeTruthy();
		expect(said()).toEqual([t("team.host.placeTells")]);
		expect(screen.queryByRole("button", { name: t("team.host.writeAnyway") })).toBeNull();
	});

	it("says above any conversation that the host has other members, or that some conversations are left out", () => {
		withHostShowing({ organization: { membershipConflict: true, leftOut: true } });
		expect(said()).toEqual([t("team.host.members"), t("team.host.leftOut")]);
		expect(composer()).toBeTruthy();
	});

	it("says that some direct messages hold nothing it can check, and how to write to someone", () => {
		withHostShowing({ organization: { unchecked: true } });
		expect(said()).toEqual([t("team.host.unchecked")]);
		expect(composer()).toBeTruthy();
	});

	it("says both in the one line of conversations it doesn't show, each on its own", () => {
		withHostShowing({ organization: { leftOut: true, unchecked: true } });
		expect(said()).toEqual([t("team.host.leftOut") + t("team.host.unchecked")]);
		const [line] = screen.getAllByRole("status");
		expect([...line.querySelectorAll("span.block")].map((each) => each.textContent)).toEqual([
			t("team.host.leftOut"),
			t("team.host.unchecked"),
		]);
	});

	it("says what a host restored from an earlier copy is missing in place of the line that it has other members", () => {
		withHostShowing({
			organization: {
				membershipConflict: true,
				restored: { lost: [{ kind: "leave", person: { principal: "prn-bo", handle: "bo" } }] },
			},
		});
		// Only its heading is a live region; the rest is read where it is.
		expect(said()).toEqual([t("team.restore.heading")]);
		expect(screen.getByRole("button", { name: t("team.restore.changes.one") })).toBeTruthy();
		expect(screen.queryByText(t("team.host.members"))).toBeNull();
	});

	it("asks an owner to check, not to ask an owner", () => {
		withHostShowing({
			owner: true,
			organization: { membershipConflict: true, leftOut: true },
			listed: { placeNotice: "closed" },
		});
		expect(said()).toEqual([
			t("team.host.membersOwner"),
			t("team.host.leftOutOwner"),
			t("team.host.placeClosedOwner"),
		]);
	});

	it("says once where messages could not be checked, at the top and in a thread apart", () => {
		withHostShowing({ missing: new Map([[C, [{ seq: 3 }]]]) });
		expect(said()).toEqual([t("team.messages.missing")]);
		fireEvent.click(screen.getByRole("button", { name: new RegExp(t("team.thread.replies.one")) }));
		expect(said()).toEqual([t("team.messages.missing")]);
	});

	it("says nothing of the host while it shows what this app followed", () => {
		withHostShowing({});
		expect(said()).toEqual([]);
		expect(composer()).toBeTruthy();
	});

	it("says nothing of its record while it holds", () => {
		withSource(<TeamChannelsMain />);
		expect(screen.queryByText(t("team.memory.notice"))).toBeNull();
		expect(screen.queryByRole("button", { name: t("team.memory.reset") })).toBeNull();
	});

	it("resets a record that does not hold only after the person confirms, saying what goes and what stays", async () => {
		const given = withBrokenMemory(true);
		expect(screen.getByRole("status").textContent).toContain(t("team.memory.notice"));
		// The conversation still shows below the one line.
		expect(screen.getByText("hello")).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: t("team.memory.reset") }));
		const dialog = screen.getByRole("dialog", { name: t("team.memory.title", { name: "Studio" }) });
		expect(dialog.textContent).toContain(t("team.memory.forgets"));
		expect(dialog.textContent).toContain(t("team.memory.keeps"));
		expect(dialog.textContent).toContain(t("team.memory.prompt"));
		expect(given.resetMemory).not.toHaveBeenCalled();
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: t("team.memory.confirm") }));
		});
		expect(given.resetMemory).toHaveBeenCalledWith("o");
		expect(screen.queryByRole("dialog")).toBeNull();
	});

	it("keeps the draft in the composer when the record is reset", async () => {
		render(<MemoryHolder />);
		const composer = t("team.composer.placeholder", { name: "#design" });
		const draft = screen.getByRole("textbox", { name: composer }) as HTMLTextAreaElement;
		fireEvent.change(draft, { target: { value: "half a thought" } });
		fireEvent.click(screen.getByRole("button", { name: t("team.memory.reset") }));
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: t("team.memory.confirm") }));
		});
		expect(screen.queryByRole("button", { name: t("team.memory.reset") })).toBeNull();
		const after = screen.getByRole("textbox", { name: composer }) as HTMLTextAreaElement;
		expect(after).toBe(draft);
		expect(after.value).toBe("half a thought");
	});

	it("does not promise a system prompt on a device that cannot ask", () => {
		withBrokenMemory(false);
		fireEvent.click(screen.getByRole("button", { name: t("team.memory.reset") }));
		const dialog = screen.getByRole("dialog");
		expect(dialog.textContent).toContain(t("team.memory.keeps"));
		expect(dialog.textContent).not.toContain(t("team.memory.prompt"));
	});

	it("keeps the dialog open and says why when a reset is refused", async () => {
		const given = actions();
		given.resetMemory = vi.fn(
			async (): Promise<TeamOutcome> => ({ taken: false, notice: { reason: "presence.cancelled" } }),
		);
		withBrokenMemory(true, given);
		fireEvent.click(screen.getByRole("button", { name: t("team.memory.reset") }));
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: t("team.memory.confirm") }));
		});
		const dialog = screen.getByRole("dialog");
		expect(dialog.textContent).toContain(t("team.notice.presenceCancelled"));
		expect(screen.getByRole("button", { name: t("team.memory.confirm") })).toBeTruthy();
	});

	it("says a record that holds again has nothing to reset", async () => {
		const given = actions();
		given.resetMemory = vi.fn(
			async (): Promise<TeamOutcome> => ({ taken: false, notice: { reason: "memory_holds" } }),
		);
		withBrokenMemory(false, given);
		fireEvent.click(screen.getByRole("button", { name: t("team.memory.reset") }));
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: t("team.memory.confirm") }));
		});
		expect(screen.getByRole("dialog").textContent).toContain(t("team.notice.memoryHolds"));
	});

describe("changes not sent yet", () => {
	function withUnsent(given = actions()) {
		const viewer = snapshot();
		render(
			<TeamChannelsProvider
				source={{
					snapshot: {
						...viewer,
						unsent: new Map([
							[
								C,
								[
									{ change: "edit", message: "x", body: "hello again" },
									{ change: "post", message: "p-1", body: "is anyone there?" },
								],
							],
						]),
					},
					actions: given,
				}}
			>
				<TeamChannelsMain />
			</TeamChannelsProvider>,
		);
		return given;
	}

	it("says an edit of one's own message is not sent yet, and sends it again as it went", async () => {
		const given = withUnsent();
		expect(screen.getByText(t("team.unsent.edit"))).toBeTruthy();
		const buttons = screen.getAllByRole("button", { name: t("team.unsent.tryAgain") });
		await act(async () => {
			fireEvent.click(buttons[0]);
		});
		expect(given.tryAgain).toHaveBeenCalledWith(C, "x");
	});

	it("shows a post not sent yet above the composer with its words, never a way to discard it", async () => {
		const given = withUnsent();
		expect(screen.getByText("is anyone there?")).toBeTruthy();
		expect(screen.queryByRole("button", { name: /discard/i })).toBeNull();
		const buttons = screen.getAllByRole("button", { name: t("team.unsent.tryAgain") });
		await act(async () => {
			fireEvent.click(buttons[buttons.length - 1]);
		});
		expect(given.tryAgain).toHaveBeenCalledWith(C, "p-1");
	});
});

});
