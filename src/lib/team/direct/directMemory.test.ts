import { beforeEach, describe, expect, it } from "vitest";
import type { KeptPost } from "@/lib/team/client/keptPosts";
import { forgetServers, keptPostsOf, rememberServer, rememberedServers, useDirectMemory } from "@/lib/team/direct/directMemory";

const KEY = "agent-ide-direct-conversations";
const post = (clientId: string, more: Partial<KeptPost> = {}): KeptPost => ({
	conversation: "cnv-1",
	clientId,
	body: "B, please.",
	after: 7,
	atMs: 1_000,
	...more,
});
const stored = () => JSON.parse(localStorage.getItem(KEY) ?? "null")?.state;
/** What a window that opens now reads. */
const reopen = async () => {
	useDirectMemory.setState({ servers: {}, kept: {} }, true);
	await useDirectMemory.persist.rehydrate();
};

beforeEach(async () => {
	localStorage.clear();
	useDirectMemory.setState({ servers: {}, kept: {} }, true);
	await useDirectMemory.persist.rehydrate();
});

describe("what the app keeps of the conversations with agents", () => {
	it("keeps each server's unanswered posts apart, through a restart", async () => {
		keptPostsOf("build").put(post("c-1", { mentions: ["prn-a"] }));
		keptPostsOf("build").put(post("c-2"));
		keptPostsOf("build").put(post("c-2", { notSent: true }));
		keptPostsOf("other").put(post("c-1", { body: "there" }));
		keptPostsOf("other").drop("c-9");
		await expect.poll(() => Object.keys(stored()?.kept ?? {})).toEqual(["build", "other"]);
		const saved = localStorage.getItem(KEY) as string;
		await reopen();
		localStorage.setItem(KEY, saved);
		await useDirectMemory.persist.rehydrate();
		expect(keptPostsOf("build").list()).toEqual([
			post("c-1", { mentions: ["prn-a"] }),
			post("c-2", { notSent: true }),
		]);
		keptPostsOf("build").drop("c-1");
		expect(keptPostsOf("build").list()).toEqual([post("c-2", { notSent: true })]);
		expect(keptPostsOf("other").list()).toEqual([post("c-1", { body: "there" })]);
	});

	it("keeps which message a post answers through a restart, and a post whose answer can't be read without it", async () => {
		const answers = { seq: 5, value: { kind: "fields", values: [{ id: "f1", value: "Monday" }] } };
		const state = {
			servers: {},
			kept: { build: { "c-1": post("c-1", { answers }), "c-2": { ...post("c-2"), answers: { seq: "five" } } } },
		};
		localStorage.setItem(KEY, JSON.stringify({ state, version: 1 }));
		await useDirectMemory.persist.rehydrate();
		expect(keptPostsOf("build").list()).toEqual([post("c-1", { answers }), post("c-2")]);
	});

	it("leaves out a stored post it can't read", async () => {
		const state = {
			servers: { build: true, odd: "yes" },
			kept: { build: { "c-1": post("c-1"), "c-2": { body: "no id" }, "c-3": { ...post("c-3"), atMs: "soon" } }, bad: 4 },
		};
		localStorage.setItem(KEY, JSON.stringify({ state, version: 1 }));
		await useDirectMemory.persist.rehydrate();
		expect(keptPostsOf("build").list()).toEqual([post("c-1")]);
		expect(keptPostsOf("bad").list()).toEqual([]);
		expect(rememberedServers()).toEqual(["build"]);
	});

	it("remembers a server by its profile alone, until its connection is gone", () => {
		rememberServer("build");
		rememberServer("other");
		rememberServer("build");
		keptPostsOf("build").put(post("c-1"));
		expect(rememberedServers()).toEqual(["build", "other"]);
		forgetServers(new Set(["other"]));
		expect(rememberedServers()).toEqual(["other"]);
		expect(keptPostsOf("build").list()).toEqual([]);
	});
});
