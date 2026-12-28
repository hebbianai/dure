import { afterEach, describe, expect, it, vi } from "vitest";
import { type RecentListRow, recentKey } from "@/lib/team/recentConversations";
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import type { HubSessions, UnifiedRow } from "./allSessions";
import { t } from "./i18n";
import { invoke } from "./invokeCommand";
import { keepDraft, keepLists, keptDraft, keepTalk, keptTalk } from "./personalKept";
import { placeId } from "./personalPlaces";
import { secretMenu, secretPort, type SecretResult } from "./secretCards";
import { createTalkView } from "./talkView";
import type { TalkController } from "./talkViewOptions";

vi.mock("./invokeCommand", () => ({ invoke: vi.fn() }));

const row: TeamRecentConversation = {
	conversation: "direct", kind: "dm", with: [{ principal: "worker", kind: "agent", agentId: "agent-1", name: "Builder" }],
	newest: { seq: 7, atMs: 1, author: "worker", text: "Example", files: 0 }, unread: 0, lastReadSeq: 7,
};
const source = { id: "computer", label: "Computer", reachable: true, readAtMs: 1, rows: [row] };
const talk: RecentListRow = { key: recentKey(source.id, row.conversation), source, row };
const hub: HubSessions = { hubId: source.id, hubLabel: source.label, reachable: true, sessions: [], secretV1: true };
const port = secretPort(talk, () => [hub])!;
const host = document.createElement("div");
let view: TalkController | undefined;
const query = vi.fn();
const command = vi.fn();
const invokeNative = vi.mocked(invoke);
const settle = async () => {
	for (let i = 0; i < 40; ++i) await Promise.resolve();
};

async function open(state = "open", secrets = port, older = false, computer = source.label) {
	keepLists(localStorage, new Map([[source.id, { readAtMs: 1, answer: { answer: "recent" } }]]), new Set([source.id]));
	document.body.append(host);
	const message = (seq: number) => ({
		id: `m-${seq}`, conversation: row.conversation, seq, author: "worker", body: "Example", createdAtMs: seq,
	});
	query.mockImplementation(async ({ range }) => {
		const newer = older && range === "latest";
		const now = older && range?.after === 6 ? "answered" : state;
		const messages = newer ? Array.from({ length: 50 }, (_, i) => message(i + 8))
			: [{ ...message(7), ask: { response: { kind: "secret" }, state: now } }];
		return { result: { answer: { answer: "messages", with: { more: newer, messages } } } };
	});
	view = createTalkView({
		row, computer, query, command, secrets,
		keep: (kept) => keepTalk(localStorage, source.id, row.conversation, kept),
		draft: {
			read: () => keptDraft(localStorage, source.id, row.conversation),
			write: (draft) => keepDraft(localStorage, source.id, row.conversation, draft),
		},
		copyText: async () => true, showFile: async () => {},
	});
	view.mount(host);
	view.setVisible(true);
	await settle();
}

function press() {
	const button = host.querySelector<HTMLButtonElement>(".talk-question button");
	expect(button).toBeTruthy();
	button?.click();
}

afterEach(() => {
	view?.dispose();
	host.replaceChildren();
	host.remove();
	localStorage.clear();
	sessionStorage.clear();
	vi.resetAllMocks();
});

describe("the phone's native entry", () => {
	it("keeps the computer direction until the local hub advertises the feature", async () => {
		let hubs: HubSessions[] = [{ ...hub, secretV1: undefined }];
		await open("open", secretPort(talk, () => hubs));
		expect(host.textContent).toContain(t("talk.question.giveOn", { computer: source.label }));
		expect(host.querySelector(".talk-question button")).toBeNull();
		hubs = [hub];
		view?.asked();
		expect(host.textContent).toContain(t("talk.secret.review"));
		expect(invokeNative).not.toHaveBeenCalled();
		const remote = { ...talk, source: { ...source, id: placeId(source.id, "server") } };
		expect(secretPort(remote, () => [hub])).toBeUndefined();
	});

	it("asks for the timed preview only on the paired computer that offers it", async () => {
		const timed = secretPort(talk, () => [{ ...hub, secretUntilV1: true }])!;
		for (const client of [port, timed]) {
			await client.inspect(7);
			await client.give();
			for (const [, args] of invokeNative.mock.calls.slice(-2)) {
				if (client === timed) expect(args).toHaveProperty("input.until", true);
				else expect(args).not.toHaveProperty("input.until");
			}
		}
	});

	it("leaves the recipient name to the computer for both ways of giving", async () => {
		invokeNative.mockResolvedValue({ result: "cancelled" });
		await port.give(7);
		await port.give();
		expect(invokeNative).toHaveBeenCalledTimes(2);
		for (const [, args] of invokeNative.mock.calls) {
			expect(args).toHaveProperty("input.agentId", "agent-1");
			expect(args).not.toHaveProperty("input.agent");
		}
	});

	it.each(["sent", "failed", "backgrounded"] as const)("keeps the marker out of phone storage after entry is %s", async (event) => {
		// The native fixture tests the real field. Here even an unexpected
		// property on a reply or failure must stay out of every web store.
		const marker = crypto.randomUUID();
		invokeNative.mockImplementationOnce(async () => {
			if (event === "backgrounded") document.dispatchEvent(new Event("visibilitychange"));
			if (event === "failed") throw Object.assign(new Error("lost reply"), { extra: marker });
			return { result: event === "sent" ? "accepted" : "cancelled", seq: 7, extra: marker } as never;
		});
		invokeNative.mockResolvedValue({ result: "refused", reason: "settled_card" });
		await open();
		const composer = host.querySelector<HTMLTextAreaElement>(".chat__input")!;
		composer.value = "Keep this draft";
		composer.dispatchEvent(new Event("input"));
		expect(host.querySelector(".talk-question input")).toBeNull();
		const before = query.mock.calls.length;
		press();
		await settle();
		if (event !== "backgrounded") expect(query.mock.calls.length).toBeGreaterThan(before);
		if (event === "failed") expect(host.textContent).toContain(t("talk.secret.unknown"));
		view?.dispose();
		expect(invokeNative).toHaveBeenCalledTimes(event === "sent" ? 2 : 1);
		expect(keptTalk(localStorage, source.id, row.conversation)).toBeDefined();
		expect(keptDraft(localStorage, source.id, row.conversation)?.text).toBe("Keep this draft");
		const seen = JSON.stringify([localStorage, sessionStorage, history.state, document.cookie, host.outerHTML,
			command.mock.calls, invokeNative.mock.calls, query.mock.calls]);
		expect(seen.includes(marker)).toBe(false);
		expect(command.mock.calls.some(([operation]) => operation.do === "post")).toBe(false);
	});

	it.each(["accepted", "unknown"] as const)("rechecks the answered card outside the newest page after %s", async (result) => {
		invokeNative.mockResolvedValueOnce({ result, seq: 7 }).mockResolvedValue({
			result: "held", label: "Example", source: { kind: "phone", name: "Study phone" },
		});
		await open("open", port, true);
		host.querySelector<HTMLButtonElement>(".agent-chat__older")!.click();
		await settle();
		press();
		await settle();
		expect(host.textContent).toContain("Study phone");
		expect(host.textContent).toContain(t("team.secret.takeBack"));
		expect(host.textContent).not.toContain(t("talk.secret.review"));
		expect(query.mock.calls.some(([ask]) => ask.range?.after === 6)).toBe(true);
	});

	it("cancels a pending preview when leaving this conversation", async () => {
		let finish!: () => void;
		invokeNative.mockImplementationOnce(() => new Promise((resolve) => { finish = () => resolve({ result: "cancelled" } as never); }))
			.mockResolvedValueOnce(undefined);
		await open();
		press();
		view?.setVisible(false);
		expect(invokeNative.mock.calls[1]?.[0]).toBe("hub_secret_leave");
		finish();
		await settle();
		expect(command.mock.calls.some(([operation]) => operation.do === "post")).toBe(false);
	});

	it.each([source.label, ""])("uses the desktop direction for an unavailable target on %s", async (computer) => {
		invokeNative.mockResolvedValue({ result: "refused", reason: "target_unavailable" });
		await open("open", port, false, computer);
		press();
		await settle();
		expect(host.textContent).toContain(computer ? t("team.secret.elsewhere", { computer }) : t("team.secret.elsewhereUnnamed"));
	});

	it("shows a bounded refusal without queuing another give", async () => {
		invokeNative.mockResolvedValue({ result: "refused", reason: "no_room" });
		await open();
		press();
		await settle();
		expect(host.textContent).toContain(t("talk.secret.full"));
		expect(invokeNative).toHaveBeenCalledTimes(1);
	});

	it("inspects a stale open card after another client gave the value", async () => {
		invokeNative.mockResolvedValueOnce({ result: "refused", reason: "settled_card" })
			.mockResolvedValue({ result: "held", label: "Example", source: { kind: "computer" } });
		await open();
		press();
		await settle();
		expect(invokeNative.mock.calls[1]?.[1]).toMatchObject({ input: { op: "inspect", seq: 7 } });
		expect(host.textContent).toContain(t("team.secret.takeBack"));
		expect(host.textContent).not.toContain(t("talk.secret.review"));
	});

	it.each([true, false])("keeps the full local time together on a sent card, repeated %s", async (repeated) => {
		const deadlineMs = 1800000000000;
		invokeNative.mockResolvedValue({ result: "held", label: "Example", source: { kind: "computer" }, deadlineMs, repeated });
		await open();
		await sentRow();
		const time = host.querySelector(".talk-question time")!;
		expect(time.getAttribute("datetime")).toBe(new Date(deadlineMs).toISOString());
		expect(time.parentElement?.textContent).toBe(t(repeated ? "team.secret.waitingUntil" : "team.secret.waitingOnce", { time: time.textContent! }));
	});

	it("rechecks an answer at the computer's deadline and retires take-back", async () => {
		invokeNative.mockResolvedValueOnce({ result: "held", label: "Example", source: { kind: "computer" }, deadlineMs: 1800000000000, nowMs: 1799999999970 })
			.mockResolvedValue({ result: "expired" });
		await open("answered");
		expect(host.textContent).toContain(t("team.secret.held", { time: host.querySelector(".talk-question time")!.textContent! }));
		await vi.waitFor(() => expect(host.textContent).toContain(t("team.secret.expired")));
		expect(host.textContent).not.toContain(t("team.secret.takeBack"));
	});

	it("reads the end reason when the deadline passes just before take-back", async () => {
		invokeNative.mockResolvedValueOnce({ result: "held", label: "Example", source: { kind: "computer" }, deadlineMs: 1800000000000 })
			.mockResolvedValueOnce({ result: "refused", reason: "settled_card" })
			.mockResolvedValue({ result: "expired" });
		await open("answered", secretPort(talk, () => [{ ...hub, secretUntilV1: true }]));
		press();
		await settle();
		expect(invokeNative.mock.calls[2]?.[1]).toMatchObject({ input: { op: "inspect", seq: 7, until: true } });
		expect(host.textContent).toContain(t("team.secret.expired"));
		expect(host.textContent).not.toContain(t("team.secret.gone"));
		expect(host.textContent).not.toContain(t("team.secret.takeBack"));
	});

	it("acknowledges a stopped card only once it is in the viewport", async () => {
		let target!: HTMLElement;
		let seen!: (entries: { isIntersecting: boolean }[]) => void;
		vi.stubGlobal("IntersectionObserver", class {
			constructor(callback: typeof seen) { seen = callback; }
			observe(node: HTMLElement) { target = node; }
			disconnect() {}
		});
		const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
		try {
			const stopped = { agent: "Mint", label: "Example" };
			invokeNative.mockResolvedValue({ result: "stopped", ...stopped });
			await open("answered", secretPort(talk, () => [{ ...hub, secretUntilV1: true }]));
			expect(host.textContent).toContain(t("team.secret.stopped", stopped));
			expect(target.textContent).toBe(t("team.secret.stopped", stopped));
			expect(target.className).toBe("talk-question__note");
			seen([{ isIntersecting: false }]);
			expect(invokeNative).toHaveBeenCalledOnce();
			seen([{ isIntersecting: true }]);
			expect(invokeNative).toHaveBeenLastCalledWith("hub_secret", { id: source.id, input: { op: "told", conversation: "direct", seq: 7 } });
		} finally {
			visibility.mockRestore();
			vi.unstubAllGlobals();
		}
	});

	it("shows the paired source and takes back with just the card identity", async () => {
		const held: SecretResult = { result: "held", label: "Example", source: { kind: "phone", name: "Study phone" } };
		invokeNative.mockResolvedValueOnce(held).mockResolvedValueOnce({ result: "taken_back" })
			.mockResolvedValue({ result: "refused", reason: "settled_card" });
		await open("answered");
		expect(host.textContent).toContain("Study phone");
		press();
		await settle();
		expect(invokeNative.mock.calls[1]).toEqual(["hub_secret", { id: source.id, input: { op: "take_back", conversation: "direct", seq: 7 } }]);
		expect(host.textContent).not.toContain("Study phone");
		expect(host.textContent).toContain(t("team.secret.takenBack"));
		expect(host.textContent).not.toContain(t("team.secret.gone"));
	});

	it("uses the accepted sequence to find a send-first card before its row arrives", async () => {
		const held = { result: "held", label: "Example", source: { kind: "phone", name: "Study phone" } };
		invokeNative.mockResolvedValueOnce({ result: "accepted", seq: 9 }).mockResolvedValueOnce(held)
			.mockResolvedValueOnce({ result: "taken_back" });
		await open();
		query.mockRejectedValue(new Error("offline"));
		view?.giveFirst?.();
		await settle();
		expect(invokeNative.mock.calls[1]?.[1]).toMatchObject({ input: { op: "inspect", seq: 9 } });
		const receipt = host.querySelector(".talk-secret-receipts")!;
		expect(receipt.textContent).toContain("Study phone");
		expect(receipt.textContent).not.toContain(t("talk.secret.asked"));
		expect(host.textContent).toContain(t("talk.secret.review"));
		receipt.querySelector("button")!.click();
		await settle();
		expect(invokeNative.mock.calls[2]?.[1]).toEqual({ id: source.id, input: { op: "take_back", conversation: "direct", seq: 9 } });
		expect(host.textContent).not.toContain(t("team.secret.takeBack"));
		expect(receipt.textContent).toContain("Study phone");
		expect(receipt.textContent).toContain(t("team.secret.takenBack"));
	});

	async function sentRow(edited = false, answers?: { seq: number }) {
		const message = {
			id: "m-8", conversation: row.conversation, seq: 8, author: "me", createdAtMs: 8,
			clientId: `offer-${"a".repeat(32)}`, body: edited ? "Publishing key" : "Instructions for the agent",
			...(edited ? { editedAtMs: 9 } : {}), answers,
		};
		query.mockResolvedValue({ result: { answer: { answer: "messages", with: { more: false, messages: [message] } } } });
		view?.told();
		await settle();
	}

	it("inspects a sent card that also answered a question in words", async () => {
		await open();
		invokeNative.mockResolvedValue({ result: "held", label: "Example", source: { kind: "computer" } });
		await sentRow(false, { seq: 7 });
		expect(host.textContent).not.toContain("Instructions for the agent");
		expect(host.textContent).toContain(t("team.secret.takeBack"));
	});

	it.each(["taken_back", "settled_card"] as const)("keeps the sent label and source on %s", async (result) => {
		await open();
		invokeNative.mockResolvedValue({ result: "held", label: "Example", source: { kind: "phone", name: "Pocket" } });
		await sentRow();
		expect(host.textContent).not.toContain("Instructions for the agent");
		expect(host.textContent).toContain("Pocket");
		expect(host.textContent).toContain(t("team.secret.takeBack"));
		invokeNative.mockResolvedValue({ result: "refused", reason: "settled_card" });
		if (result === "taken_back") {
			invokeNative.mockResolvedValueOnce({ result });
			host.querySelector<HTMLButtonElement>(".chat__row--user .talk-question button")!.click();
		} else view?.told();
		await settle();
		const card = host.querySelector(".chat__row--user .talk-question")!;
		expect(card.textContent).toContain("Example");
		expect(card.textContent).toContain(t("team.secret.givenFrom", { phone: "Pocket" }));
		expect(card.textContent).toContain(t(result === "taken_back" ? "team.secret.takenBack" : "team.secret.gone"));
		expect(card.querySelector("button")).toBeNull();
	});

	it("keeps the agent instructions out of a cached conversation while offline", async () => {
		let hubs: HubSessions[] = [];
		await open("open", secretPort(talk, () => hubs));
		await sentRow();
		expect(host.textContent).not.toContain("Instructions for the agent");
		expect(host.textContent).toContain(t("talk.secret.value"));
		expect(invokeNative).not.toHaveBeenCalled();
		hubs = [hub];
		invokeNative.mockResolvedValue({ result: "refused", reason: "settled_card" });
		view?.asked();
		await settle();
		expect(host.textContent).toContain(t("team.secret.gone"));
		hubs = [];
		view?.asked();
		expect(host.textContent).not.toContain("Instructions for the agent");
	});

	it("keeps a completed send-first edit readable after inspection", async () => {
		await open();
		invokeNative.mockResolvedValue({ result: "refused", reason: "settled_card" });
		await sentRow(true);
		expect(host.textContent).toContain("Publishing key");
		expect(host.textContent).not.toContain(t("team.secret.takeBack"));
		expect(host.textContent).toContain(t("team.secret.gone"));
	});

	it("reopens a settled sent card without assuming a source or release", async () => {
		await open();
		invokeNative.mockResolvedValue({ result: "refused", reason: "settled_card" });
		await sentRow();
		expect(host.textContent).not.toContain("Instructions for the agent");
		expect(host.textContent).toContain(t("talk.secret.value"));
		expect(host.textContent).toContain(t("team.secret.gone"));
		expect(host.textContent).not.toContain(t("team.secret.takenBack"));
	});

	it("keeps a visible decline free of a release notice", async () => {
		await open();
		invokeNative.mockResolvedValue({ result: "refused", reason: "settled_card" });
		const messages = [
			{ id: "m-7", conversation: row.conversation, seq: 7, author: "worker", body: "Example", createdAtMs: 7,
				ask: { response: { kind: "secret" }, state: "answered" } },
			{ id: "m-8", conversation: row.conversation, seq: 8, author: "me", body: "Not given", createdAtMs: 8,
				answers: { seq: 7, value: { kind: "secret", given: false } } },
		];
		query.mockResolvedValue({ result: { answer: { answer: "messages", with: { more: false, messages } } } });
		view?.told();
		await settle();
		expect(host.textContent).toContain("Not given");
		expect(host.textContent).not.toContain(t("team.secret.gone"));
		expect(host.querySelector(".talk-question button")).toBeNull();
	});

	it("explains a settled answer without claiming the command used it", async () => {
		invokeNative.mockResolvedValue({ result: "refused", reason: "settled_card" });
		await open("answered");
		expect(host.textContent).toContain(t("team.secret.gone"));
		expect(host.querySelector(".talk-question button")).toBeNull();
	});

	it("shows a person-authored held card without claiming that only one command can use it", async () => {
		await open();
		invokeNative.mockResolvedValue({ result: "held", label: "Example", source: { kind: "computer" } });
		const message = {
			id: "m-8", conversation: row.conversation, seq: 8, author: "me", body: "Example", createdAtMs: 8,
			ask: { response: { kind: "secret" }, state: "answered" },
		};
		query.mockResolvedValue({ result: { answer: { answer: "messages", with: { more: false, messages: [message] } } } });
		view?.told();
		await settle();
		expect(host.textContent).toContain(t("team.secret.takeBack"));
		expect(host.textContent).not.toContain(t("talk.secret.asked"));
	});

	it("does not reopen an accepted answer after a failed or stale timeline read", async () => {
		await open();
		invokeNative.mockResolvedValueOnce({ result: "accepted", seq: 7 })
			.mockResolvedValue({ result: "held", label: "Example", source: { kind: "computer" } });
		query.mockRejectedValueOnce(new Error("offline"));
		press();
		await settle();
		expect(host.textContent).toContain(t("team.secret.takeBack"));
		view?.told();
		await settle();
		expect(host.textContent).not.toContain(t("talk.secret.review"));
	});

	it("discards a late inspection when take-back succeeds and the timeline fails", async () => {
		const held: SecretResult = { result: "held", label: "Example", source: { kind: "phone", name: "Study phone" } };
		let finish!: () => void;
		invokeNative.mockResolvedValueOnce(held)
			.mockImplementationOnce(() => new Promise((resolve) => { finish = () => resolve(held as never); }))
			.mockResolvedValueOnce({ result: "taken_back" });
		await open("answered");
		view?.told();
		await settle();
		query.mockRejectedValue(new Error("offline"));
		press();
		await settle();
		finish();
		await settle();
		expect(host.textContent).not.toContain("Study phone");
		expect(host.querySelector(".talk-question button")).toBeNull();
	});

	it("explains an unconfirmed inspection without treating a refusal as settlement", async () => {
		invokeNative.mockResolvedValueOnce({ result: "refused", reason: "permission_required" })
			.mockRejectedValueOnce(new Error("offline"))
			.mockResolvedValue({ result: "held", label: "Example", source: { kind: "computer" } });
		await open("answered");
		expect(host.textContent).toContain(t("talk.secret.permission"));
		view?.told();
		await settle();
		expect(host.textContent).toContain(t("talk.unreachable", { computer: source.label }));
		view?.told();
		await settle();
		expect(host.textContent).toContain(t("team.secret.takeBack"));
	});

	it("opens send-first from the matching Work row and never for a different host", async () => {
		const selected = vi.fn();
		const listing = { hubs: [hub], said: [source] };
		const session = { box_id: "this-laptop", presentation: { agentId: "agent-1" } };
		const item = { source: { kind: "hub", hubId: source.id, reachable: true, session } } as UnifiedRow;
		secretMenu(item, listing, selected)[0]?.run();
		expect(selected).toHaveBeenCalledWith(talk);
		expect(secretMenu(item, { ...listing, hubs: [] }, selected)).toHaveLength(0);
		session.box_id = "server";
		expect(secretMenu(item, listing, selected)).toHaveLength(0);
		await open();
		invokeNative.mockResolvedValue({ result: "cancelled" });
		view?.giveFirst?.();
		await settle();
		expect(invokeNative.mock.calls[0]?.[1]).toMatchObject({ id: source.id, input: { op: "give", conversation: "direct", agentId: "agent-1", seq: undefined } });
	});
});
