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
		conversation: { id, kind: "channel" as const, visibility: "open" as const, name: id, lastSeq: 1 },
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
				replies: 0,
			},
		],
		lastReadSeq: 1,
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
const write = async (words: string) => {
	fireEvent.change(composer(), { target: { value: words, selectionStart: words.length } });
	fireEvent.keyDown(composer(), { key: "Enter" });
	await settle();
};
const kept = () => [...document.querySelectorAll<HTMLElement>('[data-slot="team-unsent"]')];
const refused = () => [...document.querySelectorAll<HTMLElement>('[data-slot="team-refused"]')];
const tryAgain = () => press(screen.getByRole("button", { name: t("team.unsent.tryAgain") }));
const LONG = "x".repeat(20_000);

afterEach(() => {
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
		expect(screen.getByText(t("team.notice.notSent"))).toBeTruthy();
		fireEvent.keyDown(composer(), { key: "Enter" });
		await settle();
		expect(kept()).toHaveLength(1);

		host.away(ORG, false);
		await tryAgain();
		expect(await posted()).toEqual(["first in plans", "is anyone there?"]);
		expect(kept()).toEqual([]);
		expect(screen.queryByText(t("team.notice.notSent"))).toBeNull();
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
		host.away(ORG, false);
		await tryAgain();
		expect(refused()[0].textContent).toContain(t("team.notice.tooLong"));
		expect(refused()[0].textContent).toContain(LONG);
		expect(within(refused()[0]).queryByRole("button", { name: t("team.message.edit") })).toBeNull();
	});
});

describe("files", () => {
	it("are not offered while the app has no way to send them, whatever the host grants", async () => {
		await view();
		expect(screen.queryByRole("button", { name: t("team.composer.attach") })).toBeNull();
	});
});
