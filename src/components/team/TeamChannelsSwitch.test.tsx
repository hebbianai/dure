// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TeamChannelsMain } from "@/components/team/TeamChannelsMain";
import { TeamChannelsPane } from "@/components/team/TeamChannelsPane";
import { TeamClientSource } from "@/components/team/TeamClientSource";
import { t } from "@/lib/i18n";
import { CHOICE_WAITS_MS, useChannelsView } from "@/lib/team/channelsViewStore";
import type { TeamCommand, TeamReply, TeamRefused, TeamWatched } from "@/lib/team/client/contract";
import { createFakeTeamHost, type FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import type { TeamClient } from "@/lib/team/client/teamClient";
import { conversationKey, type TeamMessage } from "@/lib/team/teamModel";

vi.mock("@/components/agents/chat/AgentChatVirtualTimeline", () => ({
	AgentChatVirtualTimeline: ({ items }: { items: { key: string; content: ReactNode }[] }) =>
		items.map((item) => <div key={item.key}>{item.content}</div>),
}));

/** A workspace whose host uses the same ids as the other's. */
function workspace(id: string, word: string): FakeOrganization {
	const message = (seq: number, extra: Partial<TeamMessage> = {}): TeamMessage => ({
		id: `msg-${seq}`,
		conversation: "general",
		seq,
		author: "prn-me",
		body: `${word} ${seq}`,
		mentions: [],
		clientId: `c-${seq}`,
		createdAtMs: seq,
		replies: 0,
		...extra,
	});
	return {
		workspace: { id, name: word, principal: "prn-me" },
		granted: ["organization.read", "conversation.create", "dm.open"],
		people: [
			{ kind: "person", id: "prn-me", name: `Me at ${word}`, handle: "me" },
			{ kind: "person", id: "prn-ray", name: `Ray at ${word}`, handle: "ray" },
		],
		conversations: [
			{
				conversation: { id: "general", kind: "channel", visibility: "open", name: `${word}-general`, lastSeq: 3 },
				members: ["prn-me", "prn-ray"],
				messages: [message(1, { replies: 1 }), message(2, { threadRoot: 1 }), message(3, { author: "prn-ray" })],
				lastReadSeq: 0,
				granted: ["conversation.read", "message.post", "thread.reply", "reaction.add"],
			},
		],
	};
}

const settle = (ms = 20) =>
	act(async () => {
		await new Promise((resolve) => setTimeout(resolve, ms));
	});

/** The view over two workspaces, `first` of them listed. `list` has the
 * device list others instead, as when the person was removed from one or a
 * join ended: never a choice of theirs. */
async function view(first: readonly string[], { late: lateList }: { late?: string } = {}) {
	const workspaces = [workspace("org-a", "harbor"), workspace("org-b", "cove")];
	const host = createFakeTeamHost(workspaces);
	const told = new Map<string, (watched: TeamWatched) => void>();
	let listed = first;
	const asked: [organization: string, read: string][] = [];
	/** The conversations as the host listed them last. */
	let conversations: readonly string[] = [];
	/** Held, what the watch tells waits: a host's answer can come first. */
	let late: (() => void)[] | undefined;
	let listNow = () => {};
	const listing = new Promise<void>((resolve) => {
		listNow = resolve;
	});
	const client: TeamClient = {
		...host.client,
		query: async (organization, query) => {
			asked.push([organization, query.read]);
			if (organization === lateList && query.read === "conversations") await listing;
			const answer = await host.client.query(organization, query);
			if ("answer" in answer && answer.answer === "conversations")
				conversations = answer.items.map((each) => each.conversation.id);
			return answer;
		},
		command: vi.fn(host.client.command),
		resetMemory: vi.fn(host.client.resetMemory),
		workspaces: async () =>
			listed.flatMap((id) => workspaces.find((each) => each.workspace.id === id)?.workspace ?? []),
		watch: (organization, onWatched) => {
			told.set(organization, onWatched);
			return host.client.watch(organization, (watched) => {
				if (late) late.push(() => onWatched(watched));
				else onWatched(watched);
			});
		},
	};
	const app = (sidebar: boolean, main = true) => (
		<TeamClientSource client={client}>
			{sidebar && <TeamChannelsPane />}
			{main && <TeamChannelsMain />}
		</TeamClientSource>
	);
	const { rerender } = render(app(true));
	await settle(30);
	return {
		host,
		client,
		told,
		/** The sidebar closed and opened again. */
		again: async () => {
			rerender(app(false));
			rerender(app(true));
			await settle();
		},
		/** The whole view closed, or its sidebar alone, and opened when told. */
		close: (what: "view" | "sidebar" = "view") => {
			rerender(app(false, what === "sidebar"));
			return async () => {
				rerender(app(true));
				await settle();
			};
		},
		/** What was asked of which host. */
		asked,
		/** The workspace whose list came late gives it. */
		listLate: async () => {
			listNow();
			await settle(40);
		},
		conversations: () => conversations,
		holdWatch() {
			late = [];
		},
		/** From now on the host answers `what` when the test does, each in its
		 * turn. */
		hold(what: TeamCommand["do"]) {
			const arrive: ((answer: TeamReply | TeamRefused) => void)[] = [];
			const command = vi.mocked(client.command).getMockImplementation();
			vi.mocked(client.command).mockImplementation((organization, asked) =>
				asked.do === what || !command
					? new Promise((resolve) => {
							arrive.push(resolve);
						})
					: command(organization, asked),
			);
			return arrive;
		},
		releaseWatch: async () => {
			const waiting = late ?? [];
			late = undefined;
			act(() => {
				for (const tell of waiting) tell();
			});
			await settle(40);
		},
		list: async (next: readonly string[], from = "org-a") => {
			listed = next;
			// Told that its person was removed from one still watched, the
			// workspaces are listed again.
			act(() => told.get(from)?.({ gap: true, events: [], removed: true }));
			await settle(30);
		},
		/** Which conversations were read, in order. */
		read: () =>
			vi.mocked(client.command).mock.calls.flatMap(([organization, command]) =>
				command.do === "mark_read" ? [[organization, command.conversation] as const] : [],
			),
		sent: (what: string) =>
			vi.mocked(client.command).mock.calls.flatMap(([to, command]) => (command.do === what ? [to] : [])),
	};
}

afterEach(() => {
	cleanup();
	useChannelsView.setState(useChannelsView.getInitialState(), true);
});

const heading = () => screen.getByRole("heading", { level: 1 }).textContent;
const channelName = () => screen.queryByRole("textbox", { name: t("team.sidebar.channelName") }) as HTMLInputElement | null;
const composer = (word: string) =>
	screen.getByPlaceholderText(t("team.composer.placeholder", { name: `#${word}-general` })) as HTMLTextAreaElement;
const writing = (name: string) =>
	screen.getByPlaceholderText(t("team.composer.placeholder", { name: `#${name}` })) as HTMLTextAreaElement;
const choose = (organization: string) => act(() => useChannelsView.getState().selectOrganization(organization));

describe("when the view goes to another workspace by itself", () => {
	it("takes no new channel's name along", async () => {
		const { list, sent } = await view(["org-a", "org-b"]);
		fireEvent.click(screen.getByRole("button", { name: t("team.sidebar.createChannel") }));
		fireEvent.change(channelName() ?? document.body, { target: { value: "harbor-plans" } });
		await list(["org-b"]);
		expect(heading()).toBe("cove-general");
		expect(channelName()).toBeNull();
		expect(sent("create_channel")).toEqual([]);
	});

	it("opens no thread there by the number of one open before", async () => {
		const { list, asked } = await view(["org-a", "org-b"]);
		fireEvent.click(screen.getByRole("button", { name: new RegExp(t("team.thread.replies.one")) }));
		await settle();
		const reply = () => screen.queryByPlaceholderText(t("team.composer.replyPlaceholder"));
		expect(reply()).toBeTruthy();
		await list(["org-b"]);
		expect(heading()).toBe("cove-general");
		expect(reply()).toBeNull();
		// Not for a moment: its host is asked for no thread.
		expect(asked).not.toContainEqual(["org-b", "thread"]);
	});

	it("has closed the new channel's field left behind when the person comes back", async () => {
		await view(["org-a", "org-b"]);
		fireEvent.click(screen.getByRole("button", { name: t("team.sidebar.createChannel") }));
		expect(channelName()).toBeTruthy();
		choose("org-b");
		await settle();
		choose("org-a");
		await settle();
		expect(heading()).toBe("harbor-general");
		expect(channelName()).toBeNull();
	});

	it("closes the thread where the conversation it is in is chosen again", async () => {
		await view(["org-a"]);
		const reply = () => screen.queryByPlaceholderText(t("team.composer.replyPlaceholder"));
		const open = async () => {
			fireEvent.click(screen.getByRole("button", { name: new RegExp(t("team.thread.replies.one")) }));
			await settle();
			expect(reply()).toBeTruthy();
		};
		await open();
		// In the sidebar: the thread names its channel too.
		const sidebar = within(screen.getByRole("navigation", { name: t("team.title") }));
		fireEvent.click(sidebar.getByRole("button", { name: /harbor-general/ }));
		expect(reply()).toBeNull();
		await open();
		choose("org-a");
		expect(reply()).toBeNull();
	});

	it("has closed a thread left behind when the person comes back to it", async () => {
		await view(["org-a"]);
		await create("random");
		await toGeneral();
		fireEvent.click(screen.getByRole("button", { name: new RegExp(t("team.thread.replies.one")) }));
		await settle();
		const reply = () => screen.queryByPlaceholderText(t("team.composer.replyPlaceholder"));
		expect(reply()).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: /random/ }));
		await settle();
		await toGeneral();
		expect(reply()).toBeNull();
	});

	it("asks there nothing that was asked of the one before", async () => {
		const { list, told, client } = await view(["org-a", "org-b"]);
		act(() => {
			for (const tell of told.values()) tell({ gap: false, events: [], checked: { memoryBroken: true } });
		});
		fireEvent.click(screen.getByRole("button", { name: t("team.memory.reset") }));
		expect(screen.getByRole("dialog", { name: t("team.memory.title", { name: "harbor" }) })).toBeTruthy();
		await list(["org-b"]);
		expect(screen.queryByRole("dialog")).toBeNull();
		expect(client.resetMemory).not.toHaveBeenCalled();
	});
});

describe("a workspace or a conversation that comes to be listed first", () => {
	it("takes no one's place, nor what is being written", async () => {
		const { list } = await view(["org-a"]);
		fireEvent.click(screen.getByRole("button", { name: t("team.sidebar.createChannel") }));
		fireEvent.change(channelName() ?? document.body, { target: { value: "harbor-plans" } });
		fireEvent.change(composer("harbor"), { target: { value: "half a thought" } });
		await list(["org-b", "org-a"]);
		expect(heading()).toBe("harbor-general");
		expect(channelName()?.value).toBe("harbor-plans");
		expect(composer("harbor").value).toBe("half a thought");
	});

	it("stays so for a conversation the person never chose", async () => {
		const { host, conversations } = await view(["org-a"]);
		fireEvent.change(composer("harbor"), { target: { value: "half a thought" } });
		// Another channel, which the host lists before it: by its id.
		act(() => {
			host.act("org-a", "prn-me", { do: "create_channel", name: "aaa", visibility: "open", clientId: "new" });
			host.restartLog("org-a");
		});
		await vi.waitFor(() => expect(conversations()).toEqual(["cnv-new", "general"]));
		await settle();
		expect(screen.getByRole("button", { name: /aaa/ })).toBeTruthy();
		expect(heading()).toBe("harbor-general");
		expect(composer("harbor").value).toBe("half a thought");
	});
});

const create = async (name: string) => {
	fireEvent.click(screen.getByRole("button", { name: t("team.sidebar.createChannel") }));
	fireEvent.change(channelName() ?? document.body, { target: { value: name } });
	await act(async () => {
		fireEvent.submit(channelName()?.closest("form") ?? document.body);
	});
	await settle();
};
const startDm = async (word: string) => {
	fireEvent.keyDown(screen.getByRole("button", { name: t("team.sidebar.startDirectMessage") }), { key: "Enter" });
	fireEvent.click(screen.getByRole("menuitem", { name: new RegExp(`Ray at ${word}`) }));
	await settle();
};
/** Back to harbor's channel: the host lists those made since before it. */
const toGeneral = async () => {
	fireEvent.click(screen.getByRole("button", { name: /harbor-general/ }));
	await settle();
	fireEvent.change(writing("harbor-general"), { target: { value: "half a thought" } });
};
const untouched = () => {
	expect(heading()).toBe("harbor-general");
	expect(writing("harbor-general").value).toBe("half a thought");
};

describe("what the person chose, and is not listed yet", () => {

	it("opens a new channel once the watch tells of it, also when something else comes first", async () => {
		const { holdWatch, releaseWatch, told } = await view(["org-a"]);
		holdWatch();
		await create("plans");
		// The host took it, and the view does not know it yet.
		expect(heading()).toBe("harbor-general");
		act(() => told.get("org-a")?.({ gap: false, events: [{ event: "unknown" }] }));
		await settle();
		await releaseWatch();
		expect(heading()).toBe("plans");
	});

	it("keeps the conversation on screen until then, not the first one listed, and reads no other", async () => {
		const { holdWatch, releaseWatch, read } = await view(["org-a"]);
		await create("random");
		await toGeneral();
		holdWatch();
		const before = read().length;
		await create("plans");
		untouched();
		expect(read().slice(before)).toEqual([]);
		await releaseWatch();
		expect(heading()).toBe("plans");
	});

	it("names people as the workspace on screen does, though the choice is in another one listed", async () => {
		await view(["org-a", "org-b"]);
		const members = () => {
			const toggle = screen.getByRole("button", { name: t("team.members.show", { count: 2 }) });
			fireEvent.click(toggle);
			const names = [/Ray at harbor/, /Ray at cove/].map((name) => screen.queryAllByText(name).length > 0);
			fireEvent.click(toggle);
			return names;
		};
		expect(members()).toEqual([true, false]);
		act(() => useChannelsView.getState().selectConversation(conversationKey("org-b", "still-to-come")));
		await settle();
		expect(heading()).toBe("harbor-general");
		expect(members()).toEqual([true, false]);
	});

	it("waits so long and no longer: one its host never lists takes no one from what they do", async () => {
		const { client, host } = await view(["org-a"]);
		await create("random");
		await toGeneral();
		const command = vi.mocked(client.command).getMockImplementation();
		vi.mocked(client.command).mockImplementation((organization, asked) =>
			asked.do === "create_channel"
				? Promise.resolve({ reply: "conversation", id: "cnv-nowhere" })
				: (command?.(organization, asked) ?? Promise.reject(new Error("no host"))),
		);
		const listed = async (name: string, clientId: string) => {
			act(() => {
				host.act("org-a", "prn-me", { do: "create_channel", name, visibility: "open", clientId });
				host.restartLog("org-a");
			});
			await vi.waitFor(() => expect(screen.getByRole("button", { name: new RegExp(name) })).toBeTruthy());
			await settle();
		};
		vi.useFakeTimers({ shouldAdvanceTime: true });
		try {
			await create("plans");
			// Another channel comes to be listed first meanwhile.
			await listed("aaa", "aaa");
			untouched();
			await act(() => vi.advanceTimersByTimeAsync(CHOICE_WAITS_MS));
			await listed("plans", "nowhere");
			untouched();
		} finally {
			vi.useRealTimers();
		}
	});

	it("opens a direct conversation, and not a channel others read", async () => {
		const { holdWatch, releaseWatch, told } = await view(["org-a"]);
		holdWatch();
		fireEvent.keyDown(screen.getByRole("button", { name: t("team.sidebar.startDirectMessage") }), { key: "Enter" });
		await act(async () => {
			fireEvent.click(screen.getByRole("menuitem", { name: /Ray at harbor/ }));
		});
		act(() => told.get("org-a")?.({ gap: false, events: [{ event: "unknown" }] }));
		await settle();
		expect(heading()).toBe("harbor-general");
		await releaseWatch();
		expect(heading()).toBe("Ray at harbor");
	});

	it("opens a workspace just joined once it is listed", async () => {
		const { list } = await view(["org-a"]);
		choose("org-b");
		await settle();
		expect(heading()).toBe("harbor-general");
		await list(["org-a", "org-b"]);
		expect(heading()).toBe("cove-general");
	});

	it("opens a conversation chosen in a workspace still to be listed, as from an alert while the app starts", async () => {
		const { list } = await view(["org-a"]);
		expect(heading()).toBe("harbor-general");
		const general = conversationKey("org-b", "general");
		act(() => useChannelsView.getState().selectConversation(general));
		await settle();
		expect(heading()).toBe("harbor-general");
		await list(["org-a", "org-b"]);
		expect(heading()).toBe("cove-general");
	});

	it("opens first where the app starts with it, though another workspace lists before", async () => {
		act(() => useChannelsView.getState().selectConversation(conversationKey("org-b", "general")));
		const { listLate, read } = await view(["org-a", "org-b"], { late: "org-b" });
		// Harbor is there already, and no one asked for it.
		expect(screen.queryByRole("heading", { level: 1, name: "harbor-general" })).toBeNull();
		await listLate();
		expect(heading()).toBe("cove-general");
		expect(read().filter(([organization]) => organization === "org-a")).toEqual([]);
	});

	it("waits no longer where the view was closed meanwhile", async () => {
		const { host, hold, close } = await view(["org-a"]);
		await create("random");
		await toGeneral();
		vi.useFakeTimers({ shouldAdvanceTime: true });
		try {
			const arrive = hold("create_channel");
			await create("plans");
			await act(async () => arrive[0]({ reply: "conversation", id: "cnv-later" }));
			const reopen = close();
			await act(() => vi.advanceTimersByTimeAsync(CHOICE_WAITS_MS));
			await reopen();
			fireEvent.change(writing("harbor-general"), { target: { value: "half a thought" } });
			act(() => {
				host.act("org-a", "prn-me", { do: "create_channel", name: "plans", visibility: "open", clientId: "later" });
				host.restartLog("org-a");
			});
			await settle(40);
			expect(screen.getByRole("button", { name: /plans/ })).toBeTruthy();
			untouched();
		} finally {
			vi.useRealTimers();
		}
	});

	it("gives way to what is asked for after it", async () => {
		const { hold, list } = await view(["org-a"]);
		await create("random");
		await toGeneral();
		choose("org-b");
		const arrive = hold("open_dm");
		await startDm("harbor");
		await list(["org-a", "org-b"]);
		expect(heading()).toBe("harbor-general");
		await act(async () => arrive[0]({ reply: "conversation", id: "cnv-random" }));
		expect(useChannelsView.getState().awaited?.organization).toBe("org-a");
	});

	it("moves no one meanwhile, also when another workspace comes to be listed first", async () => {
		for (const waits of ["a workspace", "a conversation"]) {
			const { list } = await view(["org-b"]);
			act(() => {
				const { selectOrganization, selectConversation } = useChannelsView.getState();
				if (waits === "a workspace") selectOrganization("org-c");
				else selectConversation(conversationKey("org-c", "general"));
			});
			fireEvent.change(composer("cove"), { target: { value: "half a thought" } });
			await list(["org-a", "org-b"], "org-b");
			expect(heading(), waits).toBe("cove-general");
			expect(composer("cove").value, waits).toBe("half a thought");
			cleanup();
			useChannelsView.setState(useChannelsView.getInitialState(), true);
		}
	});

	it("keeps no one from working in the workspace shown, though it is never listed", async () => {
		await view(["org-a"]);
		choose("org-b");
		await settle();
		expect(heading()).toBe("harbor-general");
		await create("plans");
		expect(channelName()).toBeNull();
		expect(heading()).toBe("plans");
	});

	it("is let go of with its workspace", async () => {
		const { holdWatch, list } = await view(["org-a", "org-b"]);
		holdWatch();
		await create("plans");
		await list(["org-b"]);
		expect(heading()).toBe("cove-general");
		fireEvent.change(composer("cove"), { target: { value: "half a thought" } });
		// The workspace comes back: the person is elsewhere by now.
		await list(["org-a", "org-b"], "org-b");
		expect(heading()).toBe("cove-general");
		expect(composer("cove").value).toBe("half a thought");
	});

	it("is settled at once where it is what the view shows already", async () => {
		const { list } = await view(["org-a", "org-b"]);
		const again = () => fireEvent.click(screen.getByRole("button", { name: /harbor-general/ }));
		again();
		// Read by now, nothing else is told of it.
		await settle();
		again();
		await list(["org-b"]);
		expect(heading()).toBe("cove-general");
		await create("plans");
		expect(channelName()).toBeNull();
		expect(heading()).toBe("plans");
	});

	it("is settled at once for the workspace shown, too: gone and back, it takes no one along", async () => {
		const { list } = await view(["org-a", "org-b"]);
		choose("org-a");
		await list(["org-b"]);
		fireEvent.change(composer("cove"), { target: { value: "half a thought" } });
		await list(["org-a", "org-b"], "org-b");
		expect(heading()).toBe("cove-general");
		expect(composer("cove").value).toBe("half a thought");
	});

	it("is let go of once the person chooses something else", async () => {
		const { list } = await view(["org-a"]);
		choose("org-b");
		choose("org-a");
		await list(["org-b", "org-a"]);
		expect(heading()).toBe("harbor-general");
	});
});

describe("an answer that comes after the person went to another workspace", () => {
	/** Asks to write to Ray in harbor, goes to cove and writes there; then
	 * harbor's host answers. */
	async function late(answer: TeamReply | TeamRefused, reopened = false) {
		const { client, again } = await view(["org-a", "org-b"]);
		let arrive: (answer: TeamReply | TeamRefused) => void = () => {};
		const command = vi.mocked(client.command).getMockImplementation();
		vi.mocked(client.command).mockImplementation((organization, asked) =>
			asked.do === "open_dm"
				? new Promise((resolve) => {
						arrive = resolve;
					})
				: (command?.(organization, asked) ?? Promise.resolve(answer)),
		);
		choose("org-a");
		fireEvent.keyDown(screen.getByRole("button", { name: t("team.sidebar.startDirectMessage") }), { key: "Enter" });
		fireEvent.click(screen.getByRole("menuitem", { name: /Ray at harbor/ }));
		await settle();
		if (reopened) await again();
		choose("org-b");
		await settle();
		fireEvent.change(composer("cove"), { target: { value: "half a thought" } });
		await act(async () => arrive(answer));
		await settle();
	}

	it("leaves them where they are, with what they wrote", async () => {
		await late({ reply: "conversation", id: "general" });
		expect(heading()).toBe("cove-general");
		expect(composer("cove").value).toBe("half a thought");
	});

	it("leaves them there also when the sidebar was closed and opened meanwhile", async () => {
		await late({ reply: "conversation", id: "general" }, true);
		expect(heading()).toBe("cove-general");
		expect(composer("cove").value).toBe("half a thought");
	});

	it("opens nothing once they chose something else, though that is still to be listed", async () => {
		for (const what of ["open_dm", "create_channel"] as const) {
			const { list, hold } = await view(["org-a"]);
			const arrive = hold(what);
			if (what === "open_dm") await startDm("harbor");
			else await create("plans");
			choose("org-b");
			await act(async () => arrive[0]({ reply: "conversation", id: "general" }));
			await settle();
			await list(["org-a", "org-b"]);
			expect(heading(), what).toBe("cove-general");
			cleanup();
			useChannelsView.setState(useChannelsView.getInitialState(), true);
		}
	});

	it("opens nothing once they chose another conversation of the same workspace", async () => {
		const { hold } = await view(["org-a"]);
		await create("random");
		const arrive = hold("create_channel");
		await create("plans");
		fireEvent.click(screen.getByRole("button", { name: /harbor-general/ }));
		await act(async () => arrive[0]({ reply: "conversation", id: "cnv-random" }));
		await settle();
		expect(heading()).toBe("harbor-general");
		// It was made all the same: its field is done with.
		expect(channelName()).toBeNull();
	});

	it("opens the last of two asked for, whichever host's answer comes first", async () => {
		for (const order of [[0, 1], [1, 0]]) {
			const { hold, conversations } = await view(["org-a"]);
			await create("random");
			const random = conversations().find((id) => id !== "general") ?? "";
			await toGeneral();
			const arrive = hold("create_channel");
			const dm = hold("open_dm");
			await create("plans");
			await startDm("harbor");
			const answers = [
				() => arrive[0]({ reply: "conversation", id: "general" }),
				() => dm[0]({ reply: "conversation", id: random }),
			];
			for (const which of order) await act(async () => answers[which]());
			await settle();
			expect(heading(), String(order)).toBe("random");
			cleanup();
			useChannelsView.setState(useChannelsView.getInitialState(), true);
		}
	});

	it("closes the field it was asked in also where the sidebar was closed meanwhile", async () => {
		const { hold, close } = await view(["org-a"]);
		for (const away of ["sidebar", "view"] as const) {
			const arrive = hold("create_channel");
			await create("plans");
			const reopen = close(away);
			await act(async () => arrive[0]({ reply: "conversation", id: "general" }));
			await reopen();
			expect(channelName(), away).toBeNull();
		}
	});

	it("closes no field opened anew in the same workspace since", async () => {
		const { hold } = await view(["org-a"]);
		const arrive = hold("create_channel");
		await create("plans");
		fireEvent.keyDown(channelName() ?? document.body, { key: "Escape" });
		expect(channelName()).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: t("team.sidebar.createChannel") }));
		fireEvent.change(channelName() ?? document.body, { target: { value: "harbor-news" } });
		await act(async () => arrive[0]({ reply: "conversation", id: "general" }));
		expect(channelName()?.value).toBe("harbor-news");
	});

	it("opens nothing where the view went elsewhere by itself, also once the workspace is back", async () => {
		const { hold, list } = await view(["org-a", "org-b"]);
		const arrive = hold("open_dm");
		await startDm("harbor");
		await list(["org-b"]);
		expect(heading()).toBe("cove-general");
		await act(async () => arrive[0]({ reply: "conversation", id: "general" }));
		await list(["org-a", "org-b"], "org-b");
		expect(heading()).toBe("cove-general");
	});

	it("closes no field that was opened in another workspace since", async () => {
		const { hold } = await view(["org-a", "org-b"]);
		const arrive = hold("create_channel");
		await create("plans");
		choose("org-b");
		await settle();
		fireEvent.click(screen.getByRole("button", { name: t("team.sidebar.createChannel") }));
		fireEvent.change(channelName() ?? document.body, { target: { value: "cove-plans" } });
		await act(async () => arrive[0]({ reply: "conversation", id: "general" }));
		expect(heading()).toBe("cove-general");
		expect(channelName()?.value).toBe("cove-plans");
	});

	it("leaves another workspace's notice alone, whichever host answers last", async () => {
		const told = () => screen.queryByText(t("team.notice.denied"));
		const { hold } = await view(["org-a", "org-b"]);
		const arrive = hold("open_dm");
		choose("org-a");
		await startDm("harbor");
		choose("org-b");
		await settle();
		await startDm("cove");
		await act(async () => arrive[1]({ refused: { reason: "denied" } }));
		expect(told()).toBeTruthy();
		// Harbor's host lets the person in there: cove's refusal stands.
		await act(async () => arrive[0]({ reply: "conversation", id: "general" }));
		expect(told()).toBeTruthy();
		choose("org-a");
		expect(told()).toBeNull();
		// And a refusal there takes nothing from cove's.
		await startDm("harbor");
		await act(async () => arrive[2]({ refused: { reason: "denied" } }));
		expect(told()).toBeTruthy();
		choose("org-b");
		expect(told()).toBeTruthy();
		// One that opens there takes back harbor's own, and no other.
		choose("org-a");
		await startDm("harbor");
		await act(async () => arrive[3]({ reply: "conversation", id: "general" }));
		expect(told()).toBeNull();
		choose("org-b");
		expect(told()).toBeTruthy();
	});

	it("takes back no refusal where it opens nothing", async () => {
		const { hold } = await view(["org-a"]);
		const arrive = hold("open_dm");
		await startDm("harbor");
		await startDm("harbor");
		await act(async () => arrive[1]({ refused: { reason: "denied" } }));
		await act(async () => arrive[0]({ reply: "conversation", id: "general" }));
		expect(screen.queryByText(t("team.notice.denied"))).toBeTruthy();
	});

	it("shows a refusal only in the workspace that refused", async () => {
		await late({ refused: { reason: "denied" } });
		const told = () => screen.queryByText(t("team.notice.denied"));
		expect(told()).toBeNull();
		choose("org-a");
		expect(told()).toBeTruthy();
	});
});
