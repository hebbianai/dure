// What this app keeps of the person's conversations with their agents
// (#2825): the servers whose conversations it showed, by their backend
// profile alone, and the person's own posts no backend has answered. Nothing
// an agent wrote is here: each backend keeps its own.
//
// Both are kept by key, so what two windows write at once is merged by the
// storage they share.
import { create } from "zustand";
import { persist } from "zustand/middleware";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { asRecord } from "@/lib/payloadGuards";
import { createReferenceAwareLocalStorage } from "@/lib/persistence/persistStorage";
import { readAnswers } from "@/lib/team/client/askContract";
import type { KeptPost, KeptPosts } from "@/lib/team/client/keptPosts";

const STORAGE_KEY = "agent-ide-direct-conversations";

type Kept = Readonly<Record<string, Readonly<Record<string, KeptPost>>>>;

interface DirectMemory {
	readonly servers: Readonly<Record<string, true>>;
	/** By backend profile, then by the post's client id. */
	readonly kept: Kept;
}

const seq = (value: unknown): value is number => Number.isSafeInteger(value) && Number(value) >= 0;

function readPost(clientId: string, value: unknown): KeptPost | undefined {
	const doc = asRecord(value);
	if (!doc || typeof doc.conversation !== "string" || typeof doc.body !== "string") return undefined;
	if (!seq(doc.after) || !seq(doc.atMs)) return undefined;
	const mentions = Array.isArray(doc.mentions) ? doc.mentions.filter((id) => typeof id === "string") : [];
	const answers = readAnswers(doc.answers);
	return {
		conversation: doc.conversation,
		clientId,
		body: doc.body,
		...(mentions.length ? { mentions } : {}),
		...(answers ? { answers } : {}),
		after: doc.after,
		atMs: doc.atMs,
		...(doc.notSent === true ? { notSent: true as const } : {}),
	};
}

function readMemory(value: unknown): DirectMemory {
	const doc = asRecord(value);
	return {
		servers: Object.fromEntries(
			Object.entries(asRecord(doc?.servers) ?? {}).flatMap(([profile, known]) =>
				known === true ? [[profile, true as const]] : [],
			),
		),
		kept: Object.fromEntries(
			Object.entries(asRecord(doc?.kept) ?? {}).map(([profile, posts]) => [
				profile,
				Object.fromEntries(
					Object.entries(asRecord(posts) ?? {}).flatMap(([clientId, raw]) => {
						const post = readPost(clientId, raw);
						return post ? [[clientId, post]] : [];
					}),
				),
			]),
		),
	};
}

export const useDirectMemory = create<DirectMemory>()(
	persist((): DirectMemory => ({ servers: {}, kept: {} }), {
		name: STORAGE_KEY,
		version: 1,
		storage: createReferenceAwareLocalStorage(),
		merge: (persisted) => readMemory(persisted),
	}),
);

if (typeof window !== "undefined") {
	window.addEventListener("storage", (event) => {
		if (event.key === STORAGE_KEY) void useDirectMemory.persist.rehydrate();
	});
}

const without = <T>(all: Readonly<Record<string, T>>, key: string): Readonly<Record<string, T>> => {
	const { [key]: _gone, ...rest } = all;
	return rest;
};

/** The posts kept for the backend behind `profile`. */
export function keptPostsOf(profile: string): KeptPosts {
	const own = () => useDirectMemory.getState().kept[profile] ?? {};
	const keep = (posts: Readonly<Record<string, KeptPost>>) =>
		useDirectMemory.setState(({ kept }) => ({
			kept: Object.keys(posts).length > 0 ? { ...kept, [profile]: posts } : without(kept, profile),
		}));
	return {
		list: () => Object.values(own()),
		put: (post) => keep({ ...own(), [post.clientId]: post }),
		drop: (clientId) => {
			if (clientId in own()) keep(without(own(), clientId));
		},
	};
}

export const rememberedServers = (): readonly string[] => Object.keys(useDirectMemory.getState().servers);

export function rememberServer(profile: string): void {
	if (useDirectMemory.getState().servers[profile]) return;
	useDirectMemory.setState(({ servers }) => ({ servers: { ...servers, [profile]: true } }));
}

/** Lets go of every server but `there`: its connection was removed. */
export function forgetServers(there: ReadonlySet<string>): void {
	const { servers, kept } = useDirectMemory.getState();
	const stays = ([profile]: [string, unknown]) => there.has(profile) || profile === LOCAL_BACKEND_PROFILE;
	const left = { servers: Object.entries(servers).filter(stays), kept: Object.entries(kept).filter(stays) };
	if (left.servers.length === Object.keys(servers).length && left.kept.length === Object.keys(kept).length) return;
	useDirectMemory.setState({ servers: Object.fromEntries(left.servers), kept: Object.fromEntries(left.kept) });
}
