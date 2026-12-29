import { describe, expect, it } from "vitest";
import { agentBox, keptDraft } from "./personalKept";
import { createAlertTaps } from "./alertTaps";
import type { ListingInput, UnifiedRow, UnifiedSource } from "./allSessions";
import type { NeedsYouCard } from "./homeProjection";
import { activatedApproval, activatedRow, saidTheWhole } from "./pushActivation";

function row(sessionId: string, source: Partial<Extract<UnifiedSource, { kind: "hub" }>> & { ready?: boolean } = {}): UnifiedRow {
	const { ready = true, ...hub } = source;
	return {
		sessionId,
		title: sessionId,
		state: "run",
		agent: "claude",
		label: "Claude",
		project: "",
		order: 0,
		source: {
			kind: "hub",
			hubId: "hub-1",
			hubLabel: "Laptop",
			reachable: true,
			session: { session_id: sessionId, ready } as Extract<UnifiedSource, { kind: "hub" }>["session"],
			...hub,
		},
	} as UnifiedRow;
}

/** Computers alone: no Host's own hub is paired. */
const listing: ListingInput = { census: [], hubs: [] };

describe("activatedRow", () => {
	it("finds the row the alert's agent key names", () => {
		const rows = [row("managed_a"), row("agent-chat")];
		expect(activatedRow(rows, { hub: "hub-1", sessionId: "agent-chat" }, listing)).toBe(rows[1]);
	});

	it("finds nothing the phone cannot open: unlisted, ended or on an unreachable computer", () => {
		const rows = [row("ended", { ready: false }), row("away", { reachable: false })];
		for (const sessionId of ["missing", "ended", "away"]) {
			expect(activatedRow(rows, { hub: "hub-1", sessionId }, listing)).toBeUndefined();
		}
	});

	it("opens the listed Chat for an owner check even while its computer is offline", () => {
		const chat = row("agent", { reachable: false });
		(chat.source.session as { agent_chat: boolean }).agent_chat = true;
		const activation = { hub: "hub-1", sessionId: "agent" };
		const press = {
			approval: { interactionSessionId: "chat-1", requestId: "p" },
			category: "dure.chat.request", choice: "deny" as const, shown: "generic",
		};
		expect(activatedRow([chat], activation, listing)).toBeUndefined();
		expect(activatedRow([chat], { ...activation, chatAnswer: press }, listing)).toBe(chat);
	});

	it("opens the agent on the computer the alert came from, not one with the same key elsewhere", () => {
		const rows = [row("managed_a"), row("managed_a", { hubId: "hub-2", hubLabel: "Desktop" })];
		expect(activatedRow(rows, { hub: "hub-2", sessionId: "managed_a" }, listing)).toBe(rows[1]);
		expect(activatedRow(rows, { hub: "hub-3", sessionId: "managed_a" }, listing)).toBeUndefined();
	});
});

describe("activatedApproval", () => {
	const card = (sessionId: string, attentionId: string, choices = ["approve", "deny"], hubId = "hub-1"): NeedsYouCard => {
		const view = row(sessionId, { hubId });
		(view.source.session as { terminal_epoch: string }).terminal_epoch = "7";
		return {
			view: { row: view },
			wait: "approval",
			approval: { attentionId, request: { toolName: "Bash", choices } },
		} as unknown as NeedsYouCard;
	};
	const press = (attentionId: string, choice: "approve" | "deny" = "approve", terminalEpoch = "7", hub = "hub-1") => ({
		hub,
		sessionId: "managed_a",
		answer: { choice, attentionId, terminalEpoch, shown: "Bash: ls" },
	});

	it("finds the card waiting on the very approval the alert named", () => {
		const cards = [card("managed_b", "attention-3"), card("managed_a", "attention-3")];
		expect(activatedApproval(cards, press("attention-3"), listing)).toBe(cards[1]);
	});

	it("finds nothing for a tap, a replaced approval, a restarted process or an answer not offered", () => {
		const cards = [card("managed_a", "attention-3", ["approve"])];
		expect(activatedApproval(cards, { hub: "hub-1", sessionId: "managed_a" }, listing)).toBeUndefined();
		expect(activatedApproval(cards, press("attention-4"), listing)).toBeUndefined();
		expect(activatedApproval(cards, press("attention-3", "approve", "8"), listing)).toBeUndefined();
		expect(activatedApproval(cards, press("attention-3", "deny"), listing)).toBeUndefined();
	});

	it("answers only the card from the computer the alert came from", () => {
		const cards = [card("managed_a", "attention-3"), card("managed_a", "attention-3", ["approve", "deny"], "hub-2")];
		expect(activatedApproval(cards, press("attention-3", "approve", "7", "hub-2"), listing)).toBe(cards[1]);
		expect(activatedApproval(cards, press("attention-3", "approve", "7", "hub-3"), listing)).toBeUndefined();
	});
});

describe("saidTheWhole", () => {
	const said = (shown: string) => ({
		choice: "approve" as const,
		attentionId: "attention-3",
		terminalEpoch: "7",
		shown,
	});
	const choices = ["approve", "deny"] as const;

	it("is so only when the alert said exactly the request, and the computer says that is all of it", () => {
		const whole = { toolName: "Bash", summary: "npm test", choices, whole: true as const };
		expect(saidTheWhole(said("Bash: npm test"), whole)).toBe(true);
		for (const shown of [
			"An agent is waiting for your approval.",
			"Bash: npm test\nThere is more.",
			"Bash: npm",
			"",
		])
			expect(saidTheWhole(said(shown), whole)).toBe(false);
		// Two lines, of which the alert said one; a path, of a Write.
		expect(saidTheWhole(said("Bash: npm test"), { ...whole, summary: "npm test\nnpm publish" })).toBe(false);
		expect(saidTheWhole(said("Write: /tmp/a"), { toolName: "Write", summary: "/tmp/a", choices })).toBe(false);
		expect(saidTheWhole(said("Bash: undefined"), { toolName: "Bash", choices, whole: true })).toBe(false);
	});
});

describe("returned replies survive navigation", () => {
	it.each(["not listed", "computer away", "ended", "moved", "attach failed", "attach overtaken", "no chat view"])(
		"keeps the words when the agent cannot open: %s", async (why) => {
			localStorage.clear();
			let screen: object = { kind: "home" };
			const target = row("agent", { reachable: why !== "computer away", ready: why !== "ended" });
			const tap = createAlertTaps(() => { throw new Error("unexpected approval"); }, {
				listing: () => ({ hubs: [], census: [] }),
				rows: () => why === "not listed" || why === "moved" ? [] : [target],
				readHubs: async () => { if (why === "moved") screen = { kind: "settings" }; },
				screen: () => screen,
				say: () => {},
				openAgent: async () => {
					if (why === "attach failed") throw new Error("attach failed");
					screen = why === "no chat view"
						? { kind: "terminal", source: { kind: "hub", id: "hub-1" }, session: { session_id: "agent" } }
						: { kind: "terminal", session: { session_id: "other" } };
				},
				restoreTerminalReply: () => {},
			} as unknown as Parameters<typeof createAlertTaps>[1]);
			await tap({ hub: "hub-1", sessionId: "agent", unsent: { text: "Keep me" } }).catch((error) => {
				expect(error.message).toBe("attach failed");
			});
			expect(keptDraft(localStorage, "hub-1", agentBox("agent"))?.replies).toEqual([{ text: "Keep me" }]);
			expect(keptDraft(localStorage, "other", agentBox("agent"))).toBeUndefined();
			expect(keptDraft(localStorage, "hub-1", agentBox("other"))).toBeUndefined();
		},
	);

	it.each(["terminal", "agent-chat"])("returns to an open %s even while the listing is away", async (kind) => {
		localStorage.clear();
		const screen = { kind, source: { kind: "hub", id: "computer", boxId: "this-laptop" }, session: { session_id: "one" } };
		const opened: string[] = [];
		const tap = createAlertTaps(() => { throw new Error("unexpected approval"); }, {
			listing: () => ({ hubs: [], census: [] }), rows: () => [], readHubs: async () => {}, screen: () => screen, say: () => {},
			restoreTerminalReply: () => opened.push("terminal"), restoreChatReply: () => opened.push("agent-chat"),
		} as unknown as Parameters<typeof createAlertTaps>[1]);
		await tap({ hub: "computer", sessionId: "one", unsent: { text: "Next" } });
		expect(opened).toEqual([kind]);
	});

	it("stores both taps before either read of the list finishes", async () => {
		localStorage.clear();
		const screen = { kind: "home" };
		const tap = createAlertTaps(() => { throw new Error("unexpected approval"); }, {
			listing: () => ({ hubs: [], census: [] }), rows: () => [], readHubs: async () => {}, screen: () => screen, say: () => {},
		} as unknown as Parameters<typeof createAlertTaps>[1]);
		const replies = ["first", "second"].map((text) => ({ text, clientId: text, interactionSessionId: "old" }));
		const opening = replies.map((unsent) => tap({ hub: "hub-1", sessionId: "agent", unsent }));
		expect(keptDraft(localStorage, "hub-1", agentBox("agent"))?.replies).toEqual(replies);
		await Promise.all(opening);
	});
});

/** An agent on a full Host's account is one row, while the Host's own hub and
 * a computer both alert for it (#2247). */
describe("an alert about an agent on a full Host's account", () => {
	const HOST = { hubId: "host-hub", label: "Build box" };
	const session = {
		session_id: "managed_a",
		box_id: "ssh:build",
		lifecycle: "ready",
	} as Extract<UnifiedSource, { kind: "hub" }>["session"];
	const onHost: ListingInput = {
		census: [],
		hubs: [{ hubId: "hub-1", hubLabel: "Laptop", reachable: true, sessions: [session] }],
		held: {
			hubs: new Map([["host-hub", HOST]]),
			servers: new Map(),
			boxes: new Map([["hub-1", new Map([["ssh:build", HOST]])]]),
		},
	};
	const fromHub = (hubId: string) => row("managed_a", { hubId, account: HOST });

	it("opens the one row home lists, whichever hub alerted", () => {
		for (const shown of ["host-hub", "hub-1"]) {
			const rows = [fromHub(shown)];
			for (const hub of ["host-hub", "hub-1"])
				expect(activatedRow(rows, { hub, sessionId: "managed_a" }, onHost)).toBe(rows[0]);
			// Another computer with a session of that id says nothing of this one.
			expect(activatedRow(rows, { hub: "hub-9", sessionId: "managed_a" }, onHost)).toBeUndefined();
		}
		const elsewhere = [row("managed_a", { hubId: "hub-2" })];
		expect(activatedRow(elsewhere, { hub: "hub-1", sessionId: "managed_a" }, onHost)).toBeUndefined();
	});

	it.each([false, true])("returns a second pairing's reply to the account's box (already open: %s)", async (already) => {
		localStorage.clear();
		const own = { ...session, session_id: "local", box_id: "this-laptop", ready: true };
		const listed = row(own.session_id, { hubId: "second", account: HOST, session: own });
		const hubs = new Map([[HOST.hubId, HOST], ["second", HOST]]);
		const agent = {
			kind: "terminal", session: own,
			source: { kind: "hub", id: "second", place: HOST.hubId, boxId: own.box_id },
		};
		let screen: object = already ? agent : { kind: "home" };
		const restored: string[] = [];
		const tap = createAlertTaps(() => { throw new Error("unexpected approval"); }, {
			listing: () => ({ ...onHost, held: { ...onHost.held, hubs } }),
			rows: () => already ? [] : [listed], screen: () => screen,
			openAgent: async () => { screen = agent; },
			restoreTerminalReply: () => restored.push(keptDraft(localStorage, HOST.hubId, agentBox(own.session_id))?.replies?.[0]?.text ?? ""),
		} as unknown as Parameters<typeof createAlertTaps>[1]);
		await tap({ hub: "second", sessionId: own.session_id, unsent: { text: "Next" } });
		expect(restored).toEqual(["Next"]);
		expect(keptDraft(localStorage, "second", agentBox(own.session_id))).toBeUndefined();
	});

	it("returns the reply to the route home selected for the same Host", async () => {
		const listed = fromHub("hub-1");
		const screen = { kind: "terminal", source: { kind: "hub", id: "hub-1" }, session };
		const restored: string[] = [];
		const tap = createAlertTaps(() => { throw new Error("unexpected approval"); }, {
			listing: () => onHost, rows: () => [listed], screen: () => screen,
			openAgent: async () => { throw new Error("already open"); },
			restoreTerminalReply: () => restored.push(keptDraft(localStorage, HOST.hubId, agentBox(session.session_id))?.replies?.[0]?.text ?? ""),
		} as unknown as Parameters<typeof createAlertTaps>[1]);
		await tap({ hub: "host-hub", sessionId: session.session_id, unsent: { text: "Next" } });
		expect(restored).toEqual(["Next"]);
	});

	it("answers that row's card, still only the very approval it named", () => {
		const view = fromHub("host-hub");
		(view.source.session as { terminal_epoch: string }).terminal_epoch = "7";
		const cards = [
			{
				view: { row: view },
				approval: { attentionId: "attention-3", request: { toolName: "Bash", choices: ["approve"] } },
			},
		] as unknown as NeedsYouCard[];
		const press = (attentionId: string) => ({
			hub: "hub-1",
			sessionId: "managed_a",
			answer: { choice: "approve" as const, attentionId, terminalEpoch: "7", shown: "Bash: ls" },
		});
		expect(activatedApproval(cards, press("attention-3"), onHost)).toBe(cards[0]);
		expect(activatedApproval(cards, press("attention-4"), onHost)).toBeUndefined();
	});
});
