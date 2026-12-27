// @vitest-environment jsdom
//
// What a person writes while the host doesn't answer, over the real store and
// screens: it is never lost, and never sent twice.

import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TeamChannelsMain } from "@/components/team/TeamChannelsMain";
import { TeamChannelsPane } from "@/components/team/TeamChannelsPane";
import { TeamClientSource } from "@/components/team/TeamClientSource";
import { t } from "@/lib/i18n";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import { createFakeTeamHost, type FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import type { TeamClient } from "@/lib/team/client/teamClient";

vi.mock("@/components/agents/chat/AgentChatVirtualTimeline", () => ({
	AgentChatVirtualTimeline: ({ items }: { items: { key: string; content: ReactNode }[] }) =>
		items.map((item) => <div key={item.key}>{item.content}</div>),
}));

const clipboard = vi.hoisted(() => ({ copied: [] as string[] }));
vi.mock("@/lib/platform/clipboardWrite", () => ({
	copyTextToClipboard: async (words: string) => {
		clipboard.copied.push(words);
	},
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
	const client: TeamClient = { ...host.client, ...change(host.client) };
	render(
		<TeamClientSource client={client}>
			<TeamChannelsPane />
			<TeamChannelsMain />
		</TeamClientSource>,
	);
	await settle();
	await open("plans");
	return {
		host,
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
const composerOfChannel = () => screen.getByPlaceholderText(t("team.composer.placeholder", { name: "#plans" })) as HTMLTextAreaElement;
const write = async (words: string) => {
	fireEvent.change(composer(), { target: { value: words, selectionStart: words.length } });
	fireEvent.keyDown(composer(), { key: "Enter" });
	await settle();
};
const kept = () => [...document.querySelectorAll<HTMLElement>('[data-slot="team-unsent"]')];
const refused = () => [...document.querySelectorAll<HTMLElement>('[data-slot="team-refused"]')];
const inThread = () => {
	const [, field] = screen.getAllByRole("textbox");
	return field as HTMLTextAreaElement;
};
const openThread = () => press(screen.getByRole("button", { name: new RegExp(t("team.thread.replies.one")) }));
const editMessage = async (words: string) => {
	await press(screen.getAllByRole("button", { name: t("team.message.edit") })[0]);
	const [field] = screen.getAllByRole("textbox") as HTMLTextAreaElement[];
	fireEvent.change(field, { target: { value: words } });
	fireEvent.keyDown(field, { key: "Enter" });
	await settle();
};
const tryAgain = () => press(screen.getByRole("button", { name: t("team.unsent.tryAgain") }));
const LONG = "x".repeat(20_000);

afterEach(() => {
	clipboard.copied.length = 0;
	cleanup();
	useChannelsView.setState(useChannelsView.getInitialState(), true);
});

describe("a message the host didn't answer", () => {
	it("leaves the composer as it is kept, and Enter sends nothing again", async () => {
		const { host, posted } = await view();
		host.away(ORG, true);
		await write("is anyone there?");
		expect(composer().value).toBe("");
		expect(kept().map((row) => row.textContent)).toEqual([expect.stringContaining("is anyone there?")]);
		// Said once, in that line, with why.
		expect(kept()[0].textContent).toContain(t("team.unsent.post"));
		expect(screen.queryByText(t("team.notice.notSent"))).toBeNull();
		await tryAgain();
		expect(kept()).toHaveLength(1);
		expect(screen.queryByText(t("team.notice.notSent"))).toBeNull();
		fireEvent.keyDown(composer(), { key: "Enter" });
		await settle();
		expect(kept()).toHaveLength(1);

		host.away(ORG, false);
		await tryAgain();
		expect(await posted()).toEqual(["first in plans", "is anyone there?"]);
		expect(kept()).toEqual([]);
	});

	it("is shown also where this device's list of what it keeps can't be read", async () => {
		let reads = 0;
		const { host } = await view((client) => ({
			unsent: async (organization) => {
				reads += 1;
				if (reads > 1) throw new Error("not now");
				return client.unsent(organization);
			},
		}));
		host.away(ORG, true);
		await write("is anyone there?");
		expect(composer().value).toBe("");
		expect(kept().map((row) => row.textContent)).toEqual([expect.stringContaining("is anyone there?")]);
	});

	it("stays in the composer where the host refused it at once", async () => {
		await view();
		await write(LONG);
		expect(composer().value).toBe(LONG);
		expect(screen.getByText(t("team.notice.tooLong"))).toBeTruthy();
		expect(refused()).toEqual([]);
	});
});

describe("a message the host refused after it was kept", () => {
	it("stays with its reason and its words, and goes back to the composer to be changed", async () => {
		const { host, posted } = await view();
		host.away(ORG, true);
		await write(LONG);
		host.away(ORG, false);
		await tryAgain();
		expect(kept()).toEqual([]);
		const [row] = refused();
		expect(row.textContent).toContain(t("team.notice.tooLong"));
		expect(row.textContent).toContain(LONG);
		expect(row.querySelector("[data-selectable]")?.textContent).toBe(LONG);

		await press(within(row).getByRole("button", { name: t("team.message.edit") }));
		expect(composer().value).toBe(LONG);
		expect(document.activeElement).toBe(composer());
		expect(refused()).toEqual([]);
		await write("shorter");
		expect(await posted()).toEqual(["first in plans", "shorter"]);
	});

	it("waits where it was written, behind what is written since, until it is closed", async () => {
		const { host } = await view();
		host.away(ORG, true);
		await write(LONG);
		host.away(ORG, false);
		// The person goes elsewhere before the host answers.
		fireEvent.click(screen.getByRole("button", { name: t("team.unsent.tryAgain") }));
		await open("random");
		expect(refused()).toEqual([]);
		await open("plans");
		expect(refused()).toHaveLength(1);
		fireEvent.change(composer(), { target: { value: "something new" } });
		await press(within(refused()[0]).getByRole("button", { name: t("team.message.edit") }));
		expect(composer().value).toBe(`something new\n\n${LONG}`);
	});

	it("goes when it is closed, with nothing sent", async () => {
		const { host, posted } = await view();
		host.away(ORG, true);
		await write(LONG);
		host.away(ORG, false);
		await tryAgain();
		await press(within(refused()[0]).getByRole("button", { name: t("common.close") }));
		expect(refused()).toEqual([]);
		expect(composer().value).toBe("");
		expect(await posted()).toEqual(["first in plans"]);
	});

	it("still mentions whom it mentioned", async () => {
		const commands: unknown[] = [];
		const { host } = await view((client) => ({
			command: async (organization, command) => {
				commands.push(command);
				return client.command(organization, command);
			},
		}));
		host.away(ORG, true);
		fireEvent.change(composer(), { target: { value: "@ra", selectionStart: 3 } });
		fireEvent.select(composer());
		await settle();
		fireEvent.keyDown(composer(), { key: "Enter" });
		await settle();
		await write(`${composer().value}${LONG}`);
		host.away(ORG, false);
		await tryAgain();
		await press(within(refused()[0]).getByRole("button", { name: t("team.message.edit") }));
		await write("@ray shorter");
		expect(commands[commands.length - 1]).toMatchObject({ do: "post", body: "@ray shorter", mentions: ["prn-ray"] });
	});

	it("is told of each one after all were sent again", async () => {
		const { host, posted } = await view();
		host.away(ORG, true);
		await write(LONG);
		await write("short");
		host.away(ORG, false);
		const { createTeamClientStore } = await import("@/lib/team/client/teamClientStore");
		const store = createTeamClientStore(host.client);
		await store.start();
		expect(await store.tryAllAgain(ORG)).toEqual({ taken: true });
		// Started again, the store still has them: nothing else does.
		store.stop();
		await store.start();
		expect(store.getState().workspaces.get(ORG)?.refused).toEqual([
			expect.objectContaining({ conversation: "plans", change: "post", body: LONG, notice: { reason: "invalid_body.too_long" } }),
		]);
		expect(await posted()).toEqual(["first in plans", "short"]);
		store.stop();
	});

	it("says under the message why an edit was refused, with its words", async () => {
		const { host } = await view();
		host.away(ORG, true);
		await press(screen.getByRole("button", { name: t("team.message.edit") }));
		const [field] = screen.getAllByRole("textbox") as HTMLTextAreaElement[];
		expect(field.value).toBe("first in plans");
		fireEvent.change(field, { target: { value: LONG } });
		fireEvent.keyDown(field, { key: "Enter" });
		await settle();
		// Kept, it leaves the field as a message leaves the composer.
		expect(screen.getAllByRole("textbox")).toEqual([composer()]);
		expect(kept().map((row) => row.textContent)).toEqual([expect.stringContaining(t("team.unsent.edit"))]);
		expect(screen.queryByText(t("team.notice.notSent"))).toBeNull();
		host.away(ORG, false);
		await tryAgain();
		expect(refused()[0].textContent).toContain(t("team.notice.tooLong"));
		expect(refused()[0].textContent).toContain(LONG);
		// The message may be another by now, so the words are there to be copied.
		expect(within(refused()[0]).queryByRole("button", { name: t("team.message.edit") })).toBeNull();
		await press(within(refused()[0]).getByRole("button", { name: t("common.copy") }));
		expect(clipboard.copied).toEqual([LONG]);
		expect(refused()).toHaveLength(1);
	});

	it("can be copied where nothing can be written any more", async () => {
		let granted = GRANTED;
		const { host } = await view((client) => ({
			query: async (organization, query) => {
				const answer = await client.query(organization, query);
				return "answer" in answer && answer.answer === "granted" ? { ...answer, actions: granted } : answer;
			},
		}));
		host.away(ORG, true);
		await write(LONG);
		host.away(ORG, false);
		await tryAgain();
		granted = ["conversation.read"];
		host.restartLog(ORG);
		await settle(60);
		expect(screen.getByText(t("team.composer.readOnly"))).toBeTruthy();
		expect(within(refused()[0]).queryByRole("button", { name: t("team.message.edit") })).toBeNull();
		await press(within(refused()[0]).getByRole("button", { name: t("common.copy") }));
		expect(clipboard.copied).toEqual([LONG]);
	});
});

describe("what the host refused", () => {
	/** A long post, refused once the host was back. */
	async function withRefused(change?: Parameters<typeof view>[0]) {
		const shown = await view(change);
		shown.host.away(ORG, true);
		await write(LONG);
		shown.host.away(ORG, false);
		await tryAgain();
		expect(refused()).toHaveLength(1);
		return shown;
	}

	it("is not taken back into a message under way, which would go with it", async () => {
		let answer = () => {};
		let slow = false;
		const { posted } = await withRefused((client) => ({
			command: async (organization, command) => {
				if (slow) await new Promise<void>((done) => { answer = done; });
				return client.command(organization, command);
			},
		}));
		slow = true;
		await write("something new");
		const edit = within(refused()[0]).getByRole("button", { name: t("team.message.edit") }) as HTMLButtonElement;
		expect(edit.disabled).toBe(true);
		fireEvent.click(edit);
		answer();
		await settle();
		expect(await posted()).toEqual(["first in plans", "something new"]);
		expect(refused()).toHaveLength(1);
		await press(edit);
		expect(composer().value).toBe(LONG);
	});

	it("stands for each time, also of one message, and under no other", async () => {
		const { host } = await view();
		await write("another of mine");
		for (const words of [LONG, `again ${LONG}`]) {
			host.away(ORG, true);
			await editMessage(words);
			host.away(ORG, false);
			await tryAgain();
		}
		expect(refused()).toHaveLength(2);
		await press(within(refused()[0]).getByRole("button", { name: t("common.close") }));
		expect(refused().map((row) => row.querySelector("[data-selectable]")?.textContent)).toEqual([`again ${LONG}`]);
		// Once a change to the message went through, the older ones are past.
		await editMessage("shorter");
		expect(refused()).toEqual([]);
	});

	it("stays when the same change is tried from two places at once, and the second finds nothing kept", async () => {
		let answer = () => {};
		let slow = false;
		const { host } = await view((client) => ({
			tryAgain: async (organization, message) => {
				const held = slow;
				const reply = await client.tryAgain(organization, message);
				if (held) await new Promise<void>((done) => { answer = done; });
				return reply;
			},
		}));
		host.away(ORG, true);
		// It starts a thread, so it stands here and in the panel.
		await editMessage(LONG);
		await openThread();
		expect(kept()).toHaveLength(2);
		host.away(ORG, false);
		const [one, other] = screen.getAllByRole("button", { name: t("team.unsent.tryAgain") });
		fireEvent.click(one);
		// Its empty answer comes after the first one's refusal.
		slow = true;
		fireEvent.click(other);
		await settle();
		expect(refused()).toHaveLength(2);
		answer();
		await settle();
		expect(refused().map((row) => row.querySelector("[data-selectable]")?.textContent)).toEqual([LONG, LONG]);
	});

	it("goes only with a change to its own message, and shows also once that was taken down", async () => {
		const { host } = await view();
		await write("another of mine");
		host.away(ORG, true);
		await editMessage(LONG);
		host.away(ORG, false);
		await tryAgain();
		// The other message is changed.
		await press(screen.getAllByRole("button", { name: t("team.message.edit") }).slice(-1)[0]);
		const [field] = screen.getAllByRole("textbox") as HTMLTextAreaElement[];
		expect(field.value).toBe("another of mine");
		fireEvent.change(field, { target: { value: "another, changed" } });
		fireEvent.keyDown(field, { key: "Enter" });
		await settle();
		expect(refused()).toHaveLength(1);
		act(() => host.takeDown(ORG, "plans", 1));
		await settle(60);
		expect(screen.getByText(t("team.message.removed"))).toBeTruthy();
		expect(refused()[0].querySelector("[data-selectable]")?.textContent).toBe(LONG);
	});

	it("says what wasn't done: the message itself stays sent", async () => {
		const { host } = await view();
		host.away(ORG, true);
		await editMessage(LONG);
		// Its new words are only there: the message still shows the old ones.
		expect(kept()[0].querySelector("[data-selectable]")?.textContent).toBe(LONG);
		host.away(ORG, false);
		await tryAgain();
		expect(refused()[0].querySelector('[role="status"]')?.textContent?.startsWith(t("team.unsent.refusedEdit"))).toBe(true);
	});

	it("shows where it was written and nowhere else", async () => {
		const { host } = await view();
		await openThread();
		host.away(ORG, true);
		fireEvent.change(inThread(), { target: { value: LONG } });
		fireEvent.keyDown(inThread(), { key: "Enter" });
		await settle();
		expect(kept()).toHaveLength(1);
		host.away(ORG, false);
		await tryAgain();
		expect(refused()).toHaveLength(1);
		const panel = inThread().closest("form")?.parentElement?.parentElement;
		expect(panel?.contains(refused()[0])).toBe(true);
		await press(within(refused()[0]).getByRole("button", { name: t("team.message.edit") }));
		expect(inThread().value).toBe(LONG);
		expect(composerOfChannel().value).toBe("");
	});

	it("still shows where the message it answered was taken down", async () => {
		const { host } = await view();
		await openThread();
		host.away(ORG, true);
		fireEvent.change(inThread(), { target: { value: LONG } });
		fireEvent.keyDown(inThread(), { key: "Enter" });
		await settle();
		host.away(ORG, false);
		act(() => host.takeDown(ORG, "plans", 1));
		await settle(60);
		expect(screen.getAllByRole("textbox")).toHaveLength(1);
		expect(kept()).toHaveLength(1);
		await tryAgain();
		expect(within(refused()[0]).getByRole("button", { name: t("common.copy") })).toBeTruthy();
	});

	it("is kept also where this device's list can't be read as the refusal comes", async () => {
		let broken = false;
		const { host } = await view((client) => ({
			unsent: async (organization) => {
				if (broken) throw new Error("not now");
				return client.unsent(organization);
			},
		}));
		host.away(ORG, true);
		await write(LONG);
		host.away(ORG, false);
		broken = true;
		await tryAgain();
		expect(refused()).toHaveLength(1);
		expect(kept()).toEqual([]);
	});

	it("is nothing the device still keeps", async () => {
		const { host } = await view((client) => ({
			tryAgain: async () => ({ refused: { reason: "unavailable" } }),
			unsent: client.unsent,
		}));
		host.away(ORG, true);
		await write("is anyone there?");
		await tryAgain();
		expect(refused()).toEqual([]);
		expect(kept()).toHaveLength(1);
	});

	it("leaves the keyboard where the person goes on", async () => {
		const { host } = await view();
		host.away(ORG, true);
		await write("is anyone there?");
		await write(LONG);
		const first = () => screen.getAllByRole("button", { name: t("team.unsent.tryAgain") })[0];
		first().focus();
		await press(first());
		// Still not answered: they may press it again.
		expect(document.activeElement).toBe(first());
		host.away(ORG, false);
		await press(first());
		expect(document.activeElement).toBe(composer());
		first().focus();
		await press(first());
		const close = within(refused()[0]).getByRole("button", { name: t("common.close") });
		// Which one it closes is told, too.
		expect(document.getElementById(close.getAttribute("aria-describedby") ?? "")?.textContent).toBe(LONG);
		close.focus();
		await press(close);
		expect(document.activeElement).toBe(composer());
	});
});

describe("files", () => {
	const picture = () => new File(["png"], "picture.png", { type: "image/png" });

	it("say that they can't be sent yet, pasted or dropped, and leave the words alone", async () => {
		await view();
		fireEvent.change(composer(), { target: { value: "look at this" } });
		for (const bring of [
			() => fireEvent.paste(composer(), { clipboardData: { files: [picture()], items: [], types: ["Files"], getData: () => "" } }),
			() => fireEvent.drop(composer(), { dataTransfer: { files: [picture()], items: [], types: ["Files"] } }),
		]) {
			// Taken here, so that the window never opens it in place of the app.
			expect(bring()).toBe(false);
			expect(screen.getByText(t("team.notice.noFiles"))).toBeTruthy();
			expect(composer().value).toBe("look at this");
			fireEvent.click(within(screen.getByRole("status")).getByRole("button", { name: t("common.close") }));
			expect(screen.queryByText(t("team.notice.noFiles"))).toBeNull();
		}
		// Words copied together with a picture of them are only words.
		const words = { files: [picture()], items: [], types: ["text/plain", "Files"], getData: (type: string) => (type === "text/plain" ? "a cell" : "") };
		expect(fireEvent.paste(composer(), { clipboardData: words })).toBe(true);
		expect(screen.queryByText(t("team.notice.noFiles"))).toBeNull();
	});

	it("are not offered while the app has no way to send them, whatever the host grants", async () => {
		await view();
		expect(screen.queryByRole("button", { name: t("team.composer.attach") })).toBeNull();
	});
});
