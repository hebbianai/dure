// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TeamChannelsMain } from "@/components/team/TeamChannelsMain";
import { TeamChannelsPane } from "@/components/team/TeamChannelsPane";
import { TeamClientSource } from "@/components/team/TeamClientSource";
import { t } from "@/lib/i18n";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import type { TeamReply, TeamRefused, TeamWatched } from "@/lib/team/client/contract";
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
async function view(first: readonly string[]) {
	const workspaces = [workspace("org-a", "harbor"), workspace("org-b", "cove")];
	const host = createFakeTeamHost(workspaces);
	const told = new Map<string, (watched: TeamWatched) => void>();
	let listed = first;
	/** The conversations as the host listed them last. */
	let conversations: readonly string[] = [];
	/** Held, what the watch tells waits: a host's answer can come first. */
	let late: (() => void)[] | undefined;
	const client: TeamClient = {
		...host.client,
		query: async (organization, query) => {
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
	const app = (sidebar: boolean) => (
		<TeamClientSource client={client}>
			{sidebar && <TeamChannelsPane />}
			<TeamChannelsMain />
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
		conversations: () => conversations,
		holdWatch() {
			late = [];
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
		sent: (what: string) =>
			vi.mocked(client.command).mock.calls.flatMap(([to, command]) => (command.do === what ? [to] : [])),
	};
}

afterEach(() => {
	cleanup();
	useChannelsView.setState({ organization: null, conversations: new Map(), panel: null, awaited: null, shown: null, creatingChannel: null });
});

const heading = () => screen.getByRole("heading", { level: 1 }).textContent;
const channelName = () => screen.queryByRole("textbox", { name: t("team.sidebar.channelName") }) as HTMLInputElement | null;
const composer = (word: string) =>
	screen.getByPlaceholderText(t("team.composer.placeholder", { name: `#${word}-general` })) as HTMLTextAreaElement;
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
		const { list } = await view(["org-a", "org-b"]);
		fireEvent.click(screen.getByRole("button", { name: new RegExp(t("team.thread.replies.one")) }));
		await settle();
		const reply = () => screen.queryByPlaceholderText(t("team.composer.replyPlaceholder"));
		expect(reply()).toBeTruthy();
		await list(["org-b"]);
		expect(heading()).toBe("cove-general");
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

describe("what the person chose, and is not listed yet", () => {
	const create = async (name: string) => {
		fireEvent.click(screen.getByRole("button", { name: t("team.sidebar.createChannel") }));
		fireEvent.change(channelName() ?? document.body, { target: { value: name } });
		await act(async () => {
			fireEvent.submit(channelName()?.closest("form") ?? document.body);
		});
		await settle();
	};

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
		act(() => useChannelsView.getState().selectConversation("org-b", general));
		await settle();
		expect(heading()).toBe("harbor-general");
		await list(["org-a", "org-b"]);
		expect(heading()).toBe("cove-general");
	});

	it("moves no one meanwhile, also when another workspace comes to be listed first", async () => {
		for (const waits of ["a workspace", "a conversation"]) {
			const { list } = await view(["org-b"]);
			act(() => {
				const { selectOrganization, selectConversation } = useChannelsView.getState();
				if (waits === "a workspace") selectOrganization("org-c");
				else selectConversation("org-c", conversationKey("org-c", "general"));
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

	it("shows a refusal only in the workspace that refused", async () => {
		await late({ refused: { reason: "denied" } });
		const told = () => screen.queryByText(t("team.notice.denied"));
		expect(told()).toBeNull();
		choose("org-a");
		expect(told()).toBeTruthy();
	});
});
