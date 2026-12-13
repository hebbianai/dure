// @vitest-environment jsdom
//
// What a person is still writing, over the real store and screens: it stays
// where it was written while this window is open, and never goes out twice.

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TeamChannelsMain } from "@/components/team/TeamChannelsMain";
import { TeamChannelsPane } from "@/components/team/TeamChannelsPane";
import { TeamClientSource } from "@/components/team/TeamClientSource";
import { t } from "@/lib/i18n";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import { createFakeTeamHost, type FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import type { TeamWatched } from "@/lib/team/client/contract";
import type { TeamClient } from "@/lib/team/client/teamClient";

vi.mock("@/components/agents/chat/AgentChatVirtualTimeline", () => ({
	AgentChatVirtualTimeline: ({ items }: { items: { key: string; content: ReactNode }[] }) =>
		items.map((item) => <div key={item.key}>{item.content}</div>),
}));

const ORG = "org-harbor";
const GRANTED = ["conversation.read", "message.post", "thread.reply", "reaction.add", "mention.person", "file.upload"];

const harbor = (): FakeOrganization => ({
	workspace: { id: ORG, name: "Harbor", principal: "prn-me" },
	granted: ["organization.read"],
	people: [
		{ kind: "person", id: "prn-me", name: "Mina", handle: "mina" },
		{ kind: "person", id: "prn-ray", name: "Ray", handle: "ray" },
	],
	conversations: ["plans", "random"].map((id) => ({
		conversation: { id, kind: "channel" as const, visibility: "open" as const, name: id, lastSeq: 2 },
		members: ["prn-me", "prn-ray"],
		messages: [
			{
				id: `${id}-1`,
				conversation: id,
				seq: 1,
				author: "prn-me",
				body: `first in ${id}`,
				mentions: [],
				clientId: `${id}-c1`,
				createdAtMs: 1,
				replies: 1,
			},
			{
				id: `${id}-2`,
				conversation: id,
				seq: 2,
				author: "prn-me",
				body: `second in ${id}`,
				mentions: [],
				clientId: `${id}-c2`,
				createdAtMs: 2,
				replies: 0,
				threadRoot: 1,
			},
		],
		lastReadSeq: 2,
		granted: GRANTED,
	})),
});

const settle = (ms = 25) => act(async () => void (await new Promise((done) => setTimeout(done, ms))));

async function view(change: (client: TeamClient) => Partial<TeamClient> = () => ({})) {
	const organization = harbor();
	const host = createFakeTeamHost([organization]);
	let listed = [ORG];
	const told = new Set<(watched: TeamWatched) => void>();
	const client: TeamClient = {
		...host.client,
		workspaces: async () => listed.map(() => organization.workspace),
		watch: (id, onWatched) => {
			told.add(onWatched);
			const stop = host.client.watch(id, onWatched);
			return () => {
				told.delete(onWatched);
				stop();
			};
		},
		...change(host.client),
	};
	// `anew` is another client over the same host, as after an off and on.
	const app = (main: boolean, anew?: object) => (
		<TeamClientSource client={anew ? { ...client } : client}>
			<TeamChannelsPane />
			{main && <TeamChannelsMain />}
		</TeamClientSource>
	);
	const { rerender } = render(app(true));
	await settle();
	await open("plans");
	return {
		host,
		/** The device lists these now, as after the person was removed from one
		 * or joined it again. */
		list: async (next: string[]) => {
			listed = next;
			for (const tell of told) act(() => tell({ gap: true, events: [], removed: true }));
			if (told.size === 0) rerender(app(true, {}));
			await settle(40);
		},
		/** Another tab, and back: the whole view goes meanwhile. */
		away: async () => {
			rerender(app(false));
			await settle();
			rerender(app(true));
			await settle();
		},
		/** The bodies the host holds of `channel`. */
		posted: async (channel = "plans") => {
			const answer = await host.client.query(ORG, { read: "timeline", conversation: channel, range: "latest", limit: 50 });
			return "answer" in answer && answer.answer === "messages" ? answer.messages.map((each) => each.body) : [];
		},
	};
}
const press = async (element: HTMLElement) => {
	fireEvent.click(element);
	await settle();
};
const open = (channel: string) => press(screen.getByRole("button", { name: new RegExp(channel) }));
/** The message box under the messages, not the one a message is edited in. */
const composer = () => screen.getAllByRole("textbox").slice(-1)[0] as HTMLTextAreaElement;
const type = async (words: string) => {
	fireEvent.change(composer(), { target: { value: words, selectionStart: words.length } });
	await settle();
};
const write = async (words: string) => {
	fireEvent.change(composer(), { target: { value: words, selectionStart: words.length } });
	fireEvent.keyDown(composer(), { key: "Enter" });
	await settle();
};
const openThread = () => press(screen.getByRole("button", { name: new RegExp(t("team.thread.replies.one")) }));

afterEach(() => {
	cleanup();
	useChannelsView.setState(useChannelsView.getInitialState(), true);
	useComposerDrafts.setState(useComposerDrafts.getInitialState(), true);
});

describe("what a person is still writing", () => {
	it("stays in its conversation while they look at another, each with its own", async () => {
		await view();
		await type("half a thought");
		await open("random");
		expect(composer().value).toBe("");
		await type("another one");
		await open("plans");
		expect(composer().value).toBe("half a thought");
		await open("random");
		expect(composer().value).toBe("another one");
	});

	it("stays while the whole view is gone, as on another tab or with team chat off", async () => {
		const { away } = await view();
		await type("half a thought");
		await away();
		expect(composer().value).toBe("half a thought");
	});

	it("keeps a thread's reply apart from its conversation's message", async () => {
		await view();
		await type("to all");
		await openThread();
		const [main, reply] = screen.getAllByRole("textbox") as HTMLTextAreaElement[];
		fireEvent.change(reply, { target: { value: "to the thread", selectionStart: 13 } });
		await press(screen.getByRole("button", { name: t("common.close") }));
		expect(main.value).toBe("to all");
		await openThread();
		expect((screen.getAllByRole("textbox")[1] as HTMLTextAreaElement).value).toBe("to the thread");
	});

	it("is gone once it went out, also where they looked elsewhere meanwhile, and can't be sent again till then", async () => {
		let answer = () => {};
		const asked: string[] = [];
		const { posted } = await view((client) => ({
			command: async (organization, command) => {
				if (command.do !== "post") return client.command(organization, command);
				asked.push(command.body);
				await new Promise<void>((done) => {
					answer = done;
				});
				return client.command(organization, command);
			},
		}));
		await write("only once");
		await open("random");
		expect(composer().readOnly).toBe(false);
		await open("plans");
		// Still going out: it shows, and Enter sends nothing more.
		expect(composer().value).toBe("only once");
		expect(composer().readOnly).toBe(true);
		fireEvent.keyDown(composer(), { key: "Enter" });
		await settle();
		expect(asked).toEqual(["only once"]);
		await open("random");
		answer();
		await settle();
		await open("plans");
		expect(composer().value).toBe("");
		expect((await posted()).filter((body) => body === "only once")).toHaveLength(1);
	});

	it("is still there with why, where it was refused while they looked elsewhere", async () => {
		let answer = () => {};
		await view((client) => ({
			command: async (organization, command) => {
				if (command.do !== "post") return client.command(organization, command);
				await new Promise<void>((done) => {
					answer = done;
				});
				return { refused: { reason: "denied" } };
			},
		}));
		await write("not here");
		await open("random");
		answer();
		await settle();
		expect(screen.queryByText(t("team.notice.denied"))).toBeNull();
		await open("plans");
		expect(composer().value).toBe("not here");
		expect(composer().readOnly).toBe(false);
		expect(screen.getByText(t("team.notice.denied"))).toBeTruthy();
	});

	it("leaves no notice behind that has no words any more", async () => {
		await view((client) => ({
			command: async (organization, command) =>
				command.do === "post" ? { refused: { reason: "denied" } } : client.command(organization, command),
		}));
		await write("not here");
		expect(screen.getByText(t("team.notice.denied"))).toBeTruthy();
		await type("");
		await open("random");
		await open("plans");
		expect(screen.queryByText(t("team.notice.denied"))).toBeNull();
		expect(useComposerDrafts.getState().drafts.size).toBe(0);
	});

	it("goes on at its end, where the field came back and was not clicked in", async () => {
		await view();
		await type("half a thought");
		await open("random");
		await open("plans");
		await press(screen.getByRole("button", { name: t("team.composer.mention") }));
		expect(composer().value).toBe("half a thought @");
		expect(composer().selectionStart).toBe("half a thought @".length);
	});

	it("is told nothing late of a notice it left behind", async () => {
		let answer = () => {};
		await view((client) => ({
			command: async (organization, command) =>
				command.do === "post"
					? { refused: { reason: "too_many_unsent", count: 3 } }
					: client.command(organization, command),
			tryAllAgain: async () => {
				await new Promise<void>((done) => {
					answer = done;
				});
				return { refused: { reason: "too_many_unsent", count: 3 } };
			},
		}));
		await write("one too many");
		await press(screen.getByRole("button", { name: t("team.unsent.tryAllAgain") }));
		await type("");
		await open("random");
		answer();
		await settle();
		expect(useComposerDrafts.getState().drafts.size).toBe(0);
	});

	it("goes with its workspace, and no other's does", async () => {
		const { list } = await view();
		await type("half a thought");
		await list([]);
		expect(useComposerDrafts.getState().drafts.size).toBe(0);
		await list([ORG]);
		await open("plans");
		expect(composer().value).toBe("");
		await type("another one");
		await list([ORG]);
		expect(composer().value).toBe("another one");
	});
});
