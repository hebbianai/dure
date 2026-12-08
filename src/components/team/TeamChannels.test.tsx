// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TeamComposer } from "@/components/team/TeamComposer";
import { TeamMessageContent } from "@/components/team/TeamMessageContent";
import { TeamMessageRow } from "@/components/team/TeamMessageRow";
import { t } from "@/lib/i18n";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import type {
	TeamChannelsActions,
	TeamChannelsSnapshot,
	TeamMessage,
	TeamPrincipal,
} from "@/lib/team/teamModel";

vi.mock("@/lib/platform/externalOpen", () => ({ openExternalUrl: vi.fn() }));

afterEach(() => {
	cleanup();
	vi.clearAllMocks();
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
		organizations: [{ id: "o", name: "Studio", personal: false }],
		organizationMembers: { o: ["mina", "ray", "theo"] },
		directory: { mina: MINA, ray: RAY, theo: THEO },
		conversations: {},
		members: { c: ["mina", "ray", "theo"] },
		messages: {},
		milestones: {},
	};
}

function actions(): TeamChannelsActions {
	return {
		post: vi.fn(async () => undefined),
		edit: vi.fn(async () => {}),
		remove: vi.fn(async () => {}),
		react: vi.fn(async () => {}),
		answer: vi.fn(async () => {}),
		markRead: vi.fn(async () => {}),
		readAttachment: vi.fn(async () => ({ mime: "image/png", dataB64: "" })),
		openAttachment: vi.fn(),
		createChannel: vi.fn(async () => undefined),
		openDirectMessage: vi.fn(async () => "d"),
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

const message = (extra: Partial<TeamMessage> = {}): TeamMessage => ({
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

	it("opens a web link in the system browser, never in the app", () => {
		render(
			<TeamMessageContent body="[spec](https://example.com/spec)" mentions={[]} viewer="mina" />,
		);
		const link = screen.getByRole("link", { name: "spec" });
		const event = new MouseEvent("click", { bubbles: true, cancelable: true });
		link.dispatchEvent(event);
		expect(event.defaultPrevented).toBe(true);
		expect(openExternalUrl).toHaveBeenCalledWith("https://example.com/spec");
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
			<TeamComposer conversation="c" granted={ALL} placeholder="Message #design" />,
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
			"c",
			{ body: "ask @theo now", mentions: ["theo"], files: [] },
			undefined,
		);
	});

	it("says the conversation is read-only when writing is not granted", () => {
		withSource(<TeamComposer conversation="c" granted={[]} placeholder="Message #design" />);
		expect(screen.getByText(t("team.composer.readOnly"))).toBeTruthy();
		expect(screen.queryByRole("textbox")).toBeNull();
	});
});

describe("TeamMessageRow", () => {
	const row = (value: TeamMessage, granted = ALL) => (
		<TeamMessageRow message={value} grouped={false} granted={granted} inThread={false} onOpenThread={vi.fn()} />
	);

	it("confirms a delete of one's own message in the row", async () => {
		const given = withSource(row(message()));
		fireEvent.click(screen.getByRole("button", { name: t("team.message.delete") }));
		expect(screen.getByText(t("team.message.deleteQuestion"))).toBeTruthy();
		expect(given.remove).not.toHaveBeenCalled();
		await act(async () => {
			const deletes = screen.getAllByRole("button", { name: t("team.message.delete") });
			fireEvent.click(deletes[deletes.length - 1] as HTMLElement);
		});
		expect(given.remove).toHaveBeenCalledWith("c", 1);
	});

	it("offers no edit or delete on someone else's message, and nothing ungranted", () => {
		withSource(row(message({ author: "ray" })));
		expect(screen.queryByRole("button", { name: t("team.message.edit") })).toBeNull();
		expect(screen.queryByRole("button", { name: t("team.message.delete") })).toBeNull();
		cleanup();
		withSource(row(message(), []));
		expect(screen.queryByRole("button", { name: t("team.message.reply") })).toBeNull();
	});

	it("keeps a deleted message's place as one line", () => {
		withSource(row(message({ body: "", deletedAtMs: 1 })));
		expect(screen.getByText(t("team.message.deleted"))).toBeTruthy();
	});
});
