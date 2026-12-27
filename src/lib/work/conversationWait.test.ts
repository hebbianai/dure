import { describe, expect, it } from "vitest";
import type { DirectConversationsState } from "@/lib/team/direct/directConversations";
import { conversationWait } from "@/lib/work/conversationWait";

type Source = DirectConversationsState["sources"][number];
const source = (profile: string, state: Source["state"], server?: string): Source => ({
	profile,
	state,
	notSent: [],
	...(server === undefined ? {} : { server }),
});

describe("what a conversation that is not read says", () => {
	it("keeps the current pane independent of a waiting server", () => {
		for (const state of ["waiting", "busy"] as const) {
			const sources = [source("local", "ready"), source("build", state, "Build server")];
			expect(conversationWait(sources, undefined, false)).toEqual({ is: "reading" });
			expect(conversationWait(sources, undefined, true)).toEqual({ is: "late" });
			expect(conversationWait(sources, "local", true)).toEqual({ is: "late" });
		}
	});

	it("is read for a while, and then says that it could not be", () => {
		const sources = [source("local", "ready"), source("build", "reading", "Build server")];
		expect(conversationWait(sources, "build", false)).toEqual({ is: "reading" });
		expect(conversationWait(sources, "build", true)).toEqual({ is: "late" });
		// Also one whose backend answers, and one of a backend the list does not hold.
		expect(conversationWait(sources, "local", true)).toEqual({ is: "late" });
		expect(conversationWait(sources, "gone", true)).toEqual({ is: "late" });
	});

	it("names the server that can't be reached at once, and this computer's backend by no name", () => {
		const sources = [source("local", "unreachable"), source("build", "unreachable", "Build server")];
		expect(conversationWait(sources, "build", false)).toEqual({ is: "unreachable", server: "Build server" });
		expect(conversationWait(sources, "local", false)).toEqual({ is: "unreachable" });
	});

	it("says of a server from before it kept conversations that it needs an update", () => {
		expect(conversationWait([source("build", "old", "Build server")], "build", false)).toEqual({ is: "old" });
	});

	it("is not about another backend's trouble", () => {
		const sources = [source("local", "ready"), source("build", "unreachable", "Build server")];
		expect(conversationWait(sources, "local", false)).toEqual({ is: "reading" });
	});

	it("says of a conversation no list holds yet which backend can't be reached", () => {
		const sources = [source("local", "ready"), source("build", "unreachable", "Build server")];
		expect(conversationWait(sources, undefined, false)).toEqual({ is: "unreachable", server: "Build server" });
		expect(conversationWait([source("local", "reading")], undefined, false)).toEqual({ is: "reading" });
		expect(conversationWait([source("local", "reading")], undefined, true)).toEqual({ is: "late" });
		// An old server's conversations are not in any list: nothing to say of it.
		expect(conversationWait([source("build", "old", "Build server")], undefined, false)).toEqual({ is: "reading" });
	});
});
