import { describe, expect, it } from "vitest";
import {
	conversationOf,
	holdsConversation,
	type LastConversation,
	loadLastConversation,
	sameConversation,
	saveLastConversation,
	shownConversation,
} from "./lastConversation";

const KEY = "dure.work.lastConversation";

/** A storage that keeps what it is given, as localStorage would. */
function memory(initial?: string) {
	const items = new Map<string, string>(initial === undefined ? [] : [[KEY, initial]]);
	return {
		items,
		getItem: (key: string) => items.get(key) ?? null,
		setItem: (key: string, value: string) => void items.set(key, value),
		removeItem: (key: string) => void items.delete(key),
	};
}

const refusing = {
	getItem: () => {
		throw new Error("blocked");
	},
	setItem: () => {
		throw new Error("blocked");
	},
	removeItem: () => {
		throw new Error("blocked");
	},
};

const agentScreen = (kind: "agent-chat" | "terminal", source: "hub" | "ssh") => ({
	kind,
	source: { kind: source, id: "alpha" },
	session: { session_id: "session-7" },
});

describe("conversationOf", () => {
	it("is a conversation's key, or an agent's computer and session", () => {
		const talk = { kind: "talk", talk: { key: '["alpha","cnv-1"]' } };
		expect(conversationOf(talk)).toEqual({ talk: '["alpha","cnv-1"]' });
		expect(conversationOf(agentScreen("agent-chat", "hub"))).toEqual({ hubId: "alpha", sessionId: "session-7" });
		expect(conversationOf(agentScreen("terminal", "hub"))).toEqual({ hubId: "alpha", sessionId: "session-7" });
	});

	it("is nothing for a terminal this phone reaches by its own SSH, or for another screen", () => {
		expect(conversationOf(agentScreen("terminal", "ssh"))).toBeUndefined();
		expect(conversationOf({ kind: "home" })).toBeUndefined();
		expect(conversationOf({ kind: "settings" })).toBeUndefined();
	});
});

describe("sameConversation", () => {
	it("tells the same conversation from another", () => {
		const talk: LastConversation = { talk: "a" };
		const session: LastConversation = { hubId: "alpha", sessionId: "s" };
		expect(sameConversation(talk, { talk: "a" })).toBe(true);
		expect(sameConversation(talk, { talk: "b" })).toBe(false);
		expect(sameConversation(session, { hubId: "alpha", sessionId: "s" })).toBe(true);
		expect(sameConversation(session, { hubId: "beta", sessionId: "s" })).toBe(false);
		expect(sameConversation(talk, session)).toBe(false);
		expect(sameConversation(undefined, undefined)).toBe(true);
		expect(sameConversation(talk, undefined)).toBe(false);
	});
});

describe("the last conversation kept on this phone", () => {
	it("is read back as it was kept, and forgotten when none is open", () => {
		const storage = memory();
		saveLastConversation({ talk: '["alpha","cnv-1"]' }, storage);
		expect(loadLastConversation(storage)).toEqual({ talk: '["alpha","cnv-1"]' });
		saveLastConversation({ hubId: "alpha", sessionId: "session-7" }, storage);
		expect(loadLastConversation(storage)).toEqual({ hubId: "alpha", sessionId: "session-7" });
		saveLastConversation(undefined, storage);
		expect(storage.items.has(KEY)).toBe(false);
		expect(loadLastConversation(storage)).toBeUndefined();
	});

	it.each([
		["nothing kept", undefined],
		["malformed JSON", "{not json"],
		["a number", "7"],
		["a string", '"talk"'],
		["an empty key", JSON.stringify({ talk: "" })],
		["a key that is no string", JSON.stringify({ talk: 3 })],
		["a session without its computer", JSON.stringify({ sessionId: "s" })],
		["a computer without its session", JSON.stringify({ hubId: "alpha" })],
		["an empty session", JSON.stringify({ hubId: "alpha", sessionId: "" })],
	])("reads as none from %s", (_, kept) => {
		expect(loadLastConversation(memory(kept))).toBeUndefined();
	});

	it("keeps only what it knows of a stored record", () => {
		expect(loadLastConversation(memory(JSON.stringify({ hubId: "alpha", sessionId: "s", extra: 1 })))).toEqual({
			hubId: "alpha",
			sessionId: "s",
		});
	});

	it("opens on the list when the storage refuses", () => {
		expect(loadLastConversation(refusing)).toBeUndefined();
		expect(() => saveLastConversation({ talk: "a" }, refusing)).not.toThrow();
		expect(() => saveLastConversation(undefined, refusing)).not.toThrow();
	});
});

describe("holdsConversation", () => {
	const session = (kind: string, hubId: string, sessionId: string) => ({ view: { row: { sessionId, source: { kind, hubId } } } });

	it("matches a conversation by its key and an agent's by its computer and session", () => {
		expect(holdsConversation({ talk: { key: "laptop\ncnv-1" } }, { talk: "laptop\ncnv-1" })).toBe(true);
		expect(holdsConversation({ talk: { key: "laptop\ncnv-2" } }, { talk: "laptop\ncnv-1" })).toBe(false);
		expect(holdsConversation(session("hub", "laptop", "s-1"), { hubId: "laptop", sessionId: "s-1" })).toBe(true);
		expect(holdsConversation(session("hub", "studio", "s-1"), { hubId: "laptop", sessionId: "s-1" })).toBe(false);
		// A row this phone reaches by its own SSH is not one a paired computer lists.
		expect(holdsConversation(session("ssh", "laptop", "s-1"), { hubId: "laptop", sessionId: "s-1" })).toBe(false);
		expect(holdsConversation({ talk: { key: "laptop\ncnv-1" } }, undefined)).toBe(false);
	});
});

describe("shownConversation", () => {
	it("names a talk, and a session's conversation of a computer or of an SSH host, apart", () => {
		const session = { session_id: "s-1" };
		const hub = shownConversation({ kind: "terminal", source: { kind: "hub", id: "laptop" }, session } as { kind: string });
		const ssh = shownConversation({ kind: "terminal", source: { kind: "ssh", id: "laptop" }, session } as { kind: string });
		const chat = shownConversation({ kind: "agent-chat", source: { kind: "hub", id: "laptop" }, session } as { kind: string });
		expect(shownConversation({ kind: "talk", talk: { key: "k" } } as { kind: string })).toBe("k");
		expect(new Set([hub, ssh])).toHaveProperty("size", 2);
		expect(chat).toBe(hub);
		expect(shownConversation({ kind: "home" })).toBeUndefined();
	});
});
