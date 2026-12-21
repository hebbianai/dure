// @vitest-environment jsdom

import { beforeEach, describe, expect, it, vi } from "vitest";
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
		keptPostsOf("build").put(post("c-2", { notSent: { reason: "not_confirmed" } }));
		keptPostsOf("other").put(post("c-1", { body: "there" }));
		keptPostsOf("other").drop("c-9");
		await expect.poll(() => Object.keys(stored()?.kept ?? {})).toEqual(["build c-1", "build c-2", "other c-1"]);
		const saved = localStorage.getItem(KEY) as string;
		await reopen();
		localStorage.setItem(KEY, saved);
		await useDirectMemory.persist.rehydrate();
		expect(keptPostsOf("build").list()).toEqual([
			post("c-1", { mentions: ["prn-a"] }),
			post("c-2", { notSent: { reason: "not_confirmed" } }),
		]);
		keptPostsOf("build").drop("c-1");
		expect(keptPostsOf("build").list()).toEqual([post("c-2", { notSent: { reason: "not_confirmed" } })]);
		expect(keptPostsOf("other").list()).toEqual([post("c-1", { body: "there" })]);
	});

	it("keeps why a post did not go out, and looks again for one without a reason", async () => {
		const why = { reason: "agent.incoming", untilMs: 9, retryAfterMs: 8, count: 7 };
		const keptAs = (id: string, more: object) => ({ profile: "build", post: { ...post(id), ...more } });
		const state = {
			servers: {},
			kept: {
				a: keptAs("c-1", { notSent: why, againMs: 2_000 }),
				// From before a reason was kept: it may have arrived.
				b: keptAs("c-2", { notSent: true }),
				c: keptAs("c-3", { notSent: { reason: 3 }, againMs: "soon" }),
			},
		};
		localStorage.setItem(KEY, JSON.stringify({ state, version: 1 }));
		await useDirectMemory.persist.rehydrate();
		expect(keptPostsOf("build").list()).toEqual([
			post("c-1", { notSent: why, againMs: 2_000 }),
			post("c-2"),
			post("c-3"),
		]);
	});

	it("tells of a change another window made to the posts", async () => {
		keptPostsOf("build").put(post("c-1"));
		await expect.poll(() => Object.keys(stored()?.kept ?? {})).toEqual(["build c-1"]);
		const heard = vi.fn();
		const stop = keptPostsOf("build").onChange(heard);
		localStorage.setItem(KEY, JSON.stringify({ state: { servers: {}, kept: {} }, version: 1 }));
		window.dispatchEvent(new StorageEvent("storage", { key: KEY }));
		await vi.waitFor(() => expect(keptPostsOf("build").list()).toEqual([]));
		expect(heard).toHaveBeenCalled();
		stop();
	});

	it("keeps which message a post answers through a restart, and a post whose answer can't be read without it", async () => {
		const answers = { seq: 5, value: { kind: "fields" as const, values: [{ id: "f1", value: "Monday" }] } };
		const state = {
			servers: {},
			kept: {
				"build c-1": { profile: "build", post: post("c-1", { answers }) },
				"build c-2": { profile: "build", post: { ...post("c-2"), answers: { seq: "five" } } },
			},
		};
		localStorage.setItem(KEY, JSON.stringify({ state, version: 1 }));
		await useDirectMemory.persist.rehydrate();
		expect(keptPostsOf("build").list()).toEqual([post("c-1", { answers }), post("c-2")]);
	});

	it("keeps the files a post carries through a restart, and sends none by itself that lost one", async () => {
		const attachments = [{ id: "att-1", name: "plan.md", mediaType: "text/markdown", bytes: 9, sha256: "ab" }];
		const state = {
			servers: {},
			kept: {
				"build c-1": { profile: "build", post: post("c-1", { attachments }) },
				"build c-2": { profile: "build", post: { ...post("c-2"), attachments: [...attachments, { id: 4 }] } },
			},
		};
		localStorage.setItem(KEY, JSON.stringify({ state, version: 1 }));
		await useDirectMemory.persist.rehydrate();
		expect(keptPostsOf("build").list()).toEqual([
			post("c-1", { attachments }),
			post("c-2", { attachments, incomplete: true }),
		]);
	});

	it("leaves out a stored post it can't read", async () => {
		const state = {
			servers: { build: true, odd: "yes" },
			kept: {
				"build c-1": { profile: "build", post: post("c-1") },
				"build c-2": { profile: "build", post: { body: "no id" } },
				"build c-3": { profile: "build", post: { ...post("c-3"), atMs: "soon" } },
				"c-4": { post: post("c-4") },
				bad: 4,
			},
		};
		localStorage.setItem(KEY, JSON.stringify({ state, version: 1 }));
		await useDirectMemory.persist.rehydrate();
		expect(keptPostsOf("build").list()).toEqual([post("c-1")]);
		expect(Object.keys(useDirectMemory.getState().kept)).toEqual(["build c-1"]);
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

	it("lets one window at a time settle a server's posts, and the others go on without waiting", async () => {
		// The browser's lock, as asked: one that is held is given to nobody
		// who asks only if it is free.
		const held = new Set<string>();
		const request = vi.spyOn(navigator.locks, "request").mockImplementation((async (
			name: string,
			options: LockOptions,
			work: (lock: Lock | null) => Promise<unknown>,
		) => {
			if (options.ifAvailable && held.has(name)) return work(null);
			held.add(name);
			try {
				return await work({ name, mode: "exclusive" } as Lock);
			} finally {
				held.delete(name);
			}
		}) as never);
		try {
			let done!: () => void;
			const first = keptPostsOf("build").alone(() => new Promise<string>((resolve) => (done = () => resolve("first"))));
			await expect(keptPostsOf("build").alone(async () => "second")).resolves.toBeUndefined();
			await expect(keptPostsOf("other").alone(async () => "other")).resolves.toBe("other");
			done();
			await expect(first).resolves.toBe("first");
			await expect(keptPostsOf("build").alone(async () => "later")).resolves.toBe("later");
		} finally {
			request.mockRestore();
		}
	});

	describe("in two windows", () => {
		/** Another window of this app: its own state over the same storage. */
		const window2 = async () => {
			vi.resetModules();
			const other = await import("@/lib/team/direct/directMemory");
			await other.useDirectMemory.persist.rehydrate();
			return other;
		};
		/** Storage tells every window but the one that wrote. */
		const told = () => window.dispatchEvent(new StorageEvent("storage", { key: KEY }));
		const ids = (posts: readonly KeptPost[]) => posts.map(({ clientId }) => clientId).sort();

		it("keeps what each of them wrote before it heard of the other", async () => {
			const other = await window2();
			keptPostsOf("build").put(post("c-1"));
			rememberServer("build");
			other.keptPostsOf("build").put(post("c-2"));
			other.keptPostsOf("more").put(post("c-3"));
			other.rememberServer("more");
			await expect.poll(() => JSON.stringify(stored())).toMatch(/^(?=.*c-1)(?=.*c-2)(?=.*c-3)/);
			told();
			await expect.poll(() => ids(keptPostsOf("build").list())).toEqual(["c-1", "c-2"]);
			expect(ids(keptPostsOf("more").list())).toEqual(["c-3"]);
			expect([...rememberedServers()].sort()).toEqual(["build", "more"]);
			expect(ids(other.keptPostsOf("build").list())).toEqual(["c-1", "c-2"]);
		});

		it("lets go of a post in both once one of them does", async () => {
			keptPostsOf("build").put(post("c-1"));
			keptPostsOf("build").put(post("c-2"));
			await expect.poll(() => JSON.stringify(stored())).toContain("c-2");
			const other = await window2();
			other.keptPostsOf("build").drop("c-1");
			keptPostsOf("build").put(post("c-3"));
			await expect.poll(() => JSON.stringify(stored())).toContain("c-3");
			await expect.poll(() => JSON.stringify(stored())).not.toContain("c-1");
			told();
			await expect.poll(() => ids(keptPostsOf("build").list())).toEqual(["c-2", "c-3"]);
		});

		it("lets go of a post one of them settled, whatever the other said of it before", async () => {
			keptPostsOf("build").put(post("c-1"));
			await expect.poll(() => JSON.stringify(stored())).toContain("c-1");
			const other = await window2();
			other.keptPostsOf("build").put(post("c-1", { notSent: { reason: "not_confirmed" } }));
			await expect.poll(() => JSON.stringify(stored())).toContain("notSent");
			keptPostsOf("build").drop("c-1");
			await expect.poll(() => stored()?.kept).toEqual({});
			told();
			await expect.poll(() => other.keptPostsOf("build").list()).toEqual([]);
			expect(keptPostsOf("build").list()).toEqual([]);
		});

		it("keeps a post written just before it hears of the other's", async () => {
			const other = await window2();
			other.keptPostsOf("build").put(post("c-2"));
			await expect.poll(() => JSON.stringify(stored())).toContain("c-2");
			// Its own write is still on its way to storage when it is told.
			keptPostsOf("build").put(post("c-1"));
			told();
			expect(ids(keptPostsOf("build").list())).toContain("c-1");
			await expect.poll(() => ids(keptPostsOf("build").list())).toEqual(["c-1", "c-2"]);
		});
	});
});
