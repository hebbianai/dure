// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ChatFileLinks } from "@/components/agents/chat/ChatFileLinks";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TeamMessageRow } from "@/components/team/TeamMessageRow";
import { presentLocalFile } from "@/lib/files/localFilePresentation";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import {
	conversationKey,
	type TeamChannelsActions,
	type TeamChannelsSnapshot,
	type TeamMessage,
	type TeamPrincipal,
} from "@/lib/team/teamModel";
import { useStore } from "@/store";
import { readHostAnswer } from "@/lib/team/client/contract";
import { t } from "@/lib/i18n";
import type { Agent, Project } from "@/types";

vi.mock("@/lib/files/localFilePresentation", () => ({ presentLocalFile: vi.fn(async () => ({})) }));
vi.mock("@/lib/platform/externalOpen", () => ({ openExternalUrl: vi.fn() }));

beforeEach(() => {
	useStore.setState({
		projects: [
			{ id: "here", kind: "local" },
			{ id: "there", kind: "ssh", sshHostId: "host-1" },
		] as Project[],
	});
});
afterEach(() => {
	cleanup();
	vi.clearAllMocks();
});

const MINA: TeamPrincipal = { kind: "person", id: "mina", name: "Mina", handle: "mina" };
const THEO: TeamPrincipal = { kind: "agent", id: "theo", name: "Theo", handle: "theo", owner: "mina", mentionableBy: "owner" };
const C = conversationKey("o", "c");
const GRANTED = ["message.post", "reaction.add"];
/** The app's agent that is Theo, at work in its own folder. */
const THEO_HERE = { id: "agent-1", projectId: "here", worktreePath: "/repo/.worktrees/a", sessionId: "s-1" } as Agent;

function snapshot(): TeamChannelsSnapshot {
	return {
		viewer: "mina",
		organizations: [{ id: "o", name: "Mina", personal: true, granted: [] }],
		organizationMembers: new Map([["o", ["mina", "theo"]]]),
		directory: new Map([
			["mina", MINA],
			["theo", THEO],
		]),
		conversations: new Map([
			[
				"o",
				[
					{
						key: C,
						conversation: { id: "c", kind: "dm", visibility: "private", lastSeq: 2 },
						lastReadSeq: 2,
						unread: 0,
						mentions: 0,
						granted: GRANTED,
					},
				],
			],
		]),
		members: new Map([[C, ["mina", "theo"]]]),
		messages: new Map(),
		milestones: new Map(),
	};
}

const message = (extra: Partial<TeamMessage>): TeamMessage => ({
	id: "c:1",
	conversation: "c",
	seq: 1,
	author: "theo",
	body: "",
	mentions: [],
	clientId: "x",
	createdAtMs: 0,
	replies: 0,
	...extra,
});

it.each([{ receipts: undefined }, { receipts: [{ seq: 1, status: "newer-state" }] }])("renders a personal message from an old or newer page: %j", ({ receipts }) => {
	const result = readHostAnswer({ answer: "messages", with: {
		messages: [message({ author: "mina", body: "My question" })], more: false, ...(receipts ? { receipts } : {}),
	} }, () => "local");
	if (!("answer" in result) || result.answer !== "messages") throw new Error("Expected a message page");
	show(result.messages[0]);
	expect(screen.getByText("My question")).toBeTruthy();
	expect(screen.queryByText(t("team.message.receipt.saved"))).toBeNull();
});

it.each([
	[undefined, "saved"],
	["true", "saved"],
	[true, "inSession"],
] as const)("shows session delivery only with explicit evidence (%s)", (inSession, shown) => {
	const result = readHostAnswer({ answer: "messages", with: {
		messages: [message({ author: "mina", body: "My question" })],
		receipts: [{ seq: 1, status: "sent", inSession }],
	} }, () => "local");
	if (!("answer" in result) || result.answer !== "messages") throw new Error("Expected a message page");
	show(result.messages[0]);
	expect(screen.getByText(t(`team.message.receipt.${shown}`))).toBeTruthy();
});

it.each([undefined, "sent", "inSession", "read", "answered"] as const)("shows only the step wait while the page reports %s", (receipt) => {
	show(message({
		author: "mina", body: "Next task", receipt,
		notDelivered: [{ agent: "theo", reason: "agent.step" }],
	}));
	expect(screen.getByText(t("team.notDelivered.agentStep", { agent: "Theo" }))).toBeTruthy();
	expect(screen.queryByRole("status")).toBeNull();
});

it.each(["sent", "read", "answered", "waits"] as const)("shows the %s receipt without a hold", (receipt) => {
	show(message({ author: "mina", body: "Next task", receipt }));
	expect(screen.getByText(t(`team.message.receipt.${receipt === "sent" ? "saved" : receipt}`))).toBeTruthy();
});

it.each(["Pocket", "Phone"])("shows the source of a sent card from %s", async (phoneName) => {
	const sent = vi.fn(async () => ({ label: "Publish key", phoneName, held: "none" }));
	show(message({ author: "mina", clientId: `offer-${"a".repeat(32)}` }), THEO_HERE,
		{ secrets: { sent } } as unknown as TeamChannelsActions);
	const line = (await screen.findByText("Publish key")).parentElement;
	const source = phoneName === "Pocket" ? t("team.secret.givenFrom", { phone: "Pocket" }) : t("team.secret.fromUnnamedPhone");
	expect(line?.textContent).toBe(`Publish key · ${source}`);
});

it("opens a sent card that also answered a question in words", async () => {
	const sent = vi.fn(async () => ({ label: "Publish key", held: "none" }));
	show(message({ author: "mina", seq: 2, answers: { seq: 1 }, clientId: `offer-${"a".repeat(32)}` }), THEO_HERE,
		{ secrets: { sent } } as unknown as TeamChannelsActions);
	expect(await screen.findByText("Publish key")).toBeTruthy();
});

it("keeps an explicit answer out of sent card inspection", () => {
	const sent = vi.fn();
	show(message({
		author: "mina", seq: 2, answers: { seq: 1, value: { kind: "secret", given: true } },
		clientId: `offer-${"a".repeat(32)}`,
	}), THEO_HERE, { secrets: { sent } } as unknown as TeamChannelsActions);
	expect(sent).not.toHaveBeenCalled();
});

it("shows the sent card's own status without another delivery line", async () => {
	const sent = vi.fn(async () => ({ label: "Publish key", held: "none" }));
	show(
		message({ author: "mina", clientId: `offer-${"a".repeat(32)}` }),
		THEO_HERE,
		{ secrets: { sent } } as unknown as TeamChannelsActions,
	);
	expect(await screen.findByText("Publish key")).toBeTruthy();
	expect(screen.queryByText(t("team.message.receipt.saved"))).toBeNull();
});

/** One message of the conversation between Mina and Theo, as Work shows it
 * for `agent`: null where the app runs no agent for the conversation. */
function show(value: TeamMessage, agent: Agent | null = THEO_HERE, actions = {} as TeamChannelsActions) {
	render(
		<ChatFileLinks agent={agent ?? undefined}>
			<TeamChannelsProvider source={{ snapshot: snapshot(), actions }}>
				<TeamMessageRow
					conversation={C}
					message={value}
					grouped={false}
					granted={GRANTED}
					inThread={false}
					onOpenThread={vi.fn()}
				/>
			</TeamChannelsProvider>
		</ChatFileLinks>,
	);
}

const link = (name: string) => screen.queryByRole("button", { name });

describe("the files an agent's message names", () => {
	it("open in Dure with a click, from the agent's folder and at the line", async () => {
		show(message({ body: "Fixed in src/app.ts:12 and `docs/notes.md`.\n\n- **/tmp/out/report.csv**" }));
		fireEvent.click(screen.getByRole("button", { name: "src/app.ts:12" }));
		fireEvent.click(screen.getByRole("button", { name: "docs/notes.md" }));
		fireEvent.click(screen.getByRole("button", { name: "/tmp/out/report.csv" }));
		await waitFor(() => expect(presentLocalFile).toHaveBeenCalledTimes(3));
		expect(presentLocalFile).toHaveBeenNthCalledWith(1, "/repo/.worktrees/a/src/app.ts", "s-1", { reveal: { line: 12 } });
		expect(presentLocalFile).toHaveBeenNthCalledWith(2, "/repo/.worktrees/a/docs/notes.md", "s-1", { reveal: undefined });
		expect(presentLocalFile).toHaveBeenNthCalledWith(3, "/tmp/out/report.csv", "s-1", { reveal: undefined });
		// The words stay as written, the path among them.
		expect(screen.getByRole("article").textContent).toContain("Fixed in src/app.ts:12 and docs/notes.md.");
	});

	it("leaves what is no file as it was: a name alone, a web address, a code block", () => {
		show(
			message({
				body: "See README.md, console.log and https://example.com/src/app.ts\n\n```\nsrc/app.ts\n```",
			}),
		);
		expect(link("README.md")).toBeNull();
		expect(link("src/app.ts")).toBeNull();
		// The address is one link to the web, whatever path it holds.
		fireEvent.click(screen.getByRole("button", { name: "https://example.com/src/app.ts" }));
		expect(openExternalUrl).toHaveBeenCalledExactlyOnceWith("https://example.com/src/app.ts");
		expect(presentLocalFile).not.toHaveBeenCalled();
	});

	it("are words in the person's own message", () => {
		show(message({ author: "mina", body: "Look at src/app.ts:12 again." }));
		expect(link("src/app.ts:12")).toBeNull();
		expect(screen.getByRole("article").textContent).toContain("Look at src/app.ts:12 again.");
	});

	it("open from a Markdown link, which shows its words alone", async () => {
		show(message({ body: "Changed [the parser](src/lib/parser.ts#L12) and **[README.md](README.md)**." }));
		fireEvent.click(screen.getByRole("button", { name: "the parser" }));
		fireEvent.click(screen.getByRole("button", { name: "README.md" }));
		await waitFor(() => expect(presentLocalFile).toHaveBeenCalledTimes(2));
		expect(presentLocalFile).toHaveBeenNthCalledWith(1, "/repo/.worktrees/a/src/lib/parser.ts", "s-1", { reveal: { line: 12 } });
		expect(presentLocalFile).toHaveBeenNthCalledWith(2, "/repo/.worktrees/a/README.md", "s-1", { reveal: undefined });
		expect(screen.getByRole("article").textContent).toContain("Changed the parser and README.md.");
		// One press opens one thing: the path in the link's words is no second link.
		cleanup();
		show(message({ body: "[src/app.ts](src/app.ts:3)" }));
		expect(screen.getAllByRole("button", { name: /app\.ts/ })).toHaveLength(1);
	});

	it("leave a Markdown link the text it was where its file cannot be opened", () => {
		const written = "See [the parser](src/lib/parser.ts#L12).";
		// The person's own message.
		show(message({ author: "mina", body: written }));
		expect(link("the parser")).toBeNull();
		expect(screen.getByRole("article").textContent).toContain(written);
		cleanup();
		// No agent of the app's writes here.
		show(message({ body: written }), null);
		expect(link("the parser")).toBeNull();
		expect(screen.getByRole("article").textContent).toContain(written);
		cleanup();
		// A path that resolves nowhere: no folder to read it from.
		show(message({ body: written }), { ...THEO_HERE, worktreePath: "" });
		expect(link("the parser")).toBeNull();
		expect(screen.getByRole("article").textContent).toContain(written);
	});

	it("leave a Markdown link to what reads as no file the text it was", () => {
		const written = "Open [settings](/settings), [the build](Makefile) or callbacks[name](arg).";
		show(message({ body: written }));
		expect(screen.getByRole("article").textContent).toContain(written);
		expect(presentLocalFile).not.toHaveBeenCalled();
		expect(openExternalUrl).not.toHaveBeenCalled();
	});

	it("are words where the app cannot read the agent's files", () => {
		// No agent of the app's writes here.
		show(message({ body: "Fixed in src/app.ts:12." }), null);
		expect(link("src/app.ts:12")).toBeNull();
		cleanup();
		// On another computer, outside a Space.
		show(message({ body: "Fixed in src/app.ts:12." }), { ...THEO_HERE, projectId: "there" });
		expect(link("src/app.ts:12")).toBeNull();
		expect(screen.getByRole("article").textContent).toContain("Fixed in src/app.ts:12.");
	});
});
