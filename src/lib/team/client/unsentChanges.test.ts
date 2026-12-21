import { describe, expect, it, vi } from "vitest";
import { channelsSnapshot } from "@/lib/team/client/channelsSource";
import { createPostSettling, type KeptPost } from "@/lib/team/client/keptPosts";
import { createUnsentChanges } from "@/lib/team/client/unsentChanges";
import { emptyWorkspace, type WorkspaceState } from "@/lib/team/client/workspaceState";

const ORG = "org-build";
const LATE = { reason: "not_confirmed" };

const kept = (more: Partial<KeptPost> = {}): KeptPost => ({
	conversation: "cnv-1",
	clientId: "c-1",
	body: "B, please.",
	after: 7,
	atMs: 1,
	...more,
});

/** The changes of one workspace whose client keeps the posts `posts`. */
function made(posts: KeptPost[]) {
	const post = vi.fn(async () => ({ refused: { reason: "unknown_attachment" } }));
	const keeper = {
		list: () => posts,
		put: (one: KeptPost) => {
			posts = [...posts.filter((each) => each.clientId !== one.clientId), one];
		},
		drop: (clientId: string) => {
			posts = posts.filter((each) => each.clientId !== clientId);
		},
		onChange: () => () => {},
		alone: <T>(work: () => Promise<T>) => work(),
	};
	const settling = createPostSettling(
		keeper,
		{ post, query: async () => ({ answer: "messages", messages: [], more: false }) },
		"prn-me",
	);
	let held: WorkspaceState = emptyWorkspace({ id: ORG, name: "Build", principal: "prn-me" });
	const unsent = createUnsentChanges(
		{
			unsent: async () => settling.unsent(),
			tryAgain: async (_organization, message) => settling.tryAgain(message),
			tryAllAgain: async (_organization, except) => settling.tryAllAgain(except),
			letGo: async (_organization, message) => settling.letGo(message),
		},
		() => held,
		(_organization, change) => {
			held = change(held);
		},
	);
	return { unsent, held: () => held, posts: () => posts, keeper };
}

describe("an answer its client keeps although it did not go out", () => {
	it("is among the refused with its reason, not among those still on their way", async () => {
		const { unsent, held } = made([kept({ notSent: LATE }), kept({ clientId: "c-2", atMs: 2 })]);
		await unsent.read(ORG);
		expect(held().unsent.map(({ message }) => message)).toEqual(["c-2"]);
		expect(held().refused).toMatchObject([{ message: "c-1", body: "B, please.", notice: LATE }]);
		// Read again, it stands once, under the same name.
		const [{ id }] = held().refused;
		await unsent.read(ORG);
		expect(held().refused.map((each) => each.id)).toEqual([id]);
	});

	it("is there once, with the host's reason, after it was tried again", async () => {
		const { unsent, held } = made([kept()]);
		await unsent.read(ORG);
		const why = { reason: "unknown_attachment" };
		expect(await unsent.tryAgain(ORG, "c-1")).toEqual({ taken: false, notice: why });
		expect(held().unsent).toEqual([]);
		expect(held().refused).toMatchObject([{ message: "c-1", notice: why }]);
		expect(held().refused).toHaveLength(1);
	});

	it("is there once after all were tried again, and is not counted as on its way", async () => {
		const { unsent, held } = made([kept(), kept({ clientId: "c-2", atMs: 2 })]);
		await unsent.read(ORG);
		expect(await unsent.tryAllAgain(ORG)).toEqual({ taken: true });
		expect(held().refused.map(({ message }) => message)).toEqual(["c-1", "c-2"]);
	});

	it("is kept no longer once the person closes it", async () => {
		const { unsent, held, posts } = made([kept({ notSent: LATE })]);
		await unsent.read(ORG);
		unsent.close(ORG, held().refused[0].id);
		expect(held().refused).toEqual([]);
		await vi.waitFor(() => expect(posts()).toEqual([]));
		await unsent.read(ORG);
		expect(held().refused).toEqual([]);
	});

	it("follows what another window did with it", async () => {
		const { unsent, held, keeper } = made([kept({ notSent: LATE }), kept({ clientId: "c-2", atMs: 2 })]);
		await unsent.read(ORG);
		// Edited there: its words are in that window's box, and in no other.
		keeper.drop("c-1");
		await unsent.heard(ORG);
		expect(held().refused).toEqual([]);
		// Told as not sent by whoever asked the host first.
		keeper.put(kept({ clientId: "c-2", atMs: 2, notSent: LATE }));
		await unsent.heard(ORG);
		expect(held().unsent).toEqual([]);
		expect(held().refused).toMatchObject([{ message: "c-2", notice: LATE }]);
		// Sent again there, it is on its way here too.
		keeper.put(kept({ clientId: "c-2", atMs: 2 }));
		await unsent.heard(ORG);
		expect(held().unsent).toMatchObject([{ message: "c-2" }]);
		expect(held().refused).toEqual([]);
	});

	it("is not told as without an answer while it goes out for the first time", async () => {
		const { unsent, held, keeper } = made([]);
		await unsent.read(ORG);
		keeper.put(kept());
		await unsent.heard(ORG);
		expect(held().unsent).toEqual([]);
	});

	it("hands the view what Edit puts back, and nothing of how it is kept", async () => {
		const attachments = [{ id: "att-1", name: "a.png", mediaType: "image/png", bytes: 3, sha256: "0".repeat(64) }];
		const answers = { seq: 3 };
		const { unsent, held } = made([kept({ notSent: LATE, attachments, answers })]);
		await unsent.read(ORG);
		const snapshot = channelsSnapshot({ read: true, workspaces: new Map([[ORG, held()]]) } as never, ORG);
		expect([...(snapshot.refused?.values() ?? [])]).toEqual([
			[{ id: held().refused[0].id, change: "post", message: "c-1", body: "B, please.", attachments, answers, notice: LATE }],
		]);
	});
});
