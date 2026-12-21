// What this app keeps of the person's conversations with their agents
// (#2825): the servers whose conversations it showed, by their backend
// profile alone, and the person's own posts no backend has answered. Nothing
// an agent wrote is here: each backend keeps its own.
//
// Every window writes this. Each server and each post has a key of its own,
// and what two windows changed is merged key by key.
import { create } from "zustand";
import { persist } from "zustand/middleware";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { asRecord } from "@/lib/payloadGuards";
import {
	convergeDurableRecord,
	createFieldwiseDurableStateConvergence,
	DURABLE_FIELD_MISSING,
	type DurableFieldConvergence,
} from "@/lib/persistence/durableWriteCoordinator";
import { createReferenceAwareLocalStorage } from "@/lib/persistence/persistStorage";
import { readAnswers } from "@/lib/team/client/askContract";
import { readAttachment } from "@/lib/team/client/contract";
import type { KeptPost, KeptPosts } from "@/lib/team/client/keptPosts";
import { count, each, moment } from "@/lib/team/client/wireReaders";
import type { TeamNotice } from "@/lib/team/teamModel";

const STORAGE_KEY = "agent-ide-direct-conversations";

/** A post, and the profile of the backend it is for. */
interface Held {
	readonly profile: string;
	readonly post: KeptPost;
}

type DirectMemory = {
	readonly servers: Readonly<Record<string, true>>;
	/** By `keyOf`. */
	readonly kept: Readonly<Record<string, Held>>;
};

const keyOf = (profile: string, clientId: string) => `${profile} ${clientId}`;

/** Why a post did not go out. Without a reason, as from before one was kept,
 * it may have arrived: it is looked for again. */
function readNotSent(value: unknown): TeamNotice | undefined {
	const doc = asRecord(value);
	if (!doc || typeof doc.reason !== "string") return undefined;
	return {
		reason: doc.reason,
		...(moment(doc.untilMs) ? { untilMs: doc.untilMs } : {}),
		...(count(doc.retryAfterMs) ? { retryAfterMs: doc.retryAfterMs } : {}),
		...(count(doc.count) ? { count: doc.count } : {}),
	};
}

function readPost(value: unknown): KeptPost | undefined {
	const doc = asRecord(value);
	if (!doc || typeof doc.conversation !== "string" || typeof doc.body !== "string") return undefined;
	if (typeof doc.clientId !== "string") return undefined;
	if (!count(doc.after) || !moment(doc.atMs)) return undefined;
	const mentions = Array.isArray(doc.mentions) ? doc.mentions.filter((id) => typeof id === "string") : [];
	const answers = readAnswers(doc.answers);
	const attachments = each(doc.attachments, readAttachment);
	const notSent = readNotSent(doc.notSent);
	const lostOne = Array.isArray(doc.attachments) && attachments.length < doc.attachments.length;
	return {
		conversation: doc.conversation,
		clientId: doc.clientId,
		body: doc.body,
		...(mentions.length ? { mentions } : {}),
		...(answers ? { answers } : {}),
		...(attachments.length ? { attachments } : {}),
		after: doc.after,
		atMs: doc.atMs,
		...(moment(doc.againMs) ? { againMs: doc.againMs } : {}),
		...(notSent ? { notSent } : {}),
		...(doc.incomplete === true || lostOne ? { incomplete: true as const } : {}),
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
			Object.values(asRecord(doc?.kept) ?? {}).flatMap((value) => {
				const held = asRecord(value);
				const post = readPost(held?.post);
				if (typeof held?.profile !== "string" || !post) return [];
				return [[keyOf(held.profile, post.clientId), { profile: held.profile, post }]];
			}),
		),
	};
}

/** A post that either window let go of is gone, whatever the other wrote of it
 * meanwhile: it arrived, or its words are with the person. */
const convergeKept: DurableFieldConvergence<DirectMemory["kept"]> = (base, local, remote) => {
	const merged = convergeDurableRecord(base, local, remote);
	if (
		base === DURABLE_FIELD_MISSING ||
		local === DURABLE_FIELD_MISSING ||
		remote === DURABLE_FIELD_MISSING ||
		merged === DURABLE_FIELD_MISSING
	)
		return merged;
	return Object.fromEntries(
		Object.entries(merged).filter(([key]) => !(key in base) || (key in local && key in remote)),
	);
};

const storage = createReferenceAwareLocalStorage<DirectMemory>({
	convergeState: createFieldwiseDurableStateConvergence<DirectMemory>({
		servers: convergeDurableRecord,
		kept: convergeKept,
	}),
});

export const useDirectMemory = create<DirectMemory>()(
	persist((): DirectMemory => ({ servers: {}, kept: {} }), {
		name: STORAGE_KEY,
		version: 1,
		storage,
		merge: (persisted) => readMemory(persisted),
	}),
);

if (typeof window !== "undefined") {
	window.addEventListener("storage", (event) => {
		if (event.key !== STORAGE_KEY) return;
		// This window's own last write may still be on its way: it is merged
		// with the other's first. One that fails stays as it is here.
		void storage.reconcile(STORAGE_KEY).then(
			() => useDirectMemory.persist.rehydrate(),
			() => undefined,
		);
	});
}

const without = <T>(all: Readonly<Record<string, T>>, key: string): Readonly<Record<string, T>> => {
	const { [key]: _gone, ...rest } = all;
	return rest;
};

/** The posts kept for the backend behind `profile`. */
export function keptPostsOf(profile: string): KeptPosts {
	return {
		list: () =>
			Object.values(useDirectMemory.getState().kept).flatMap((held) => (held.profile === profile ? [held.post] : [])),
		put: (post) =>
			useDirectMemory.setState(({ kept }) => ({
				kept: { ...kept, [keyOf(profile, post.clientId)]: { profile, post } },
			})),
		drop: (clientId) => {
			const key = keyOf(profile, clientId);
			const { kept } = useDirectMemory.getState();
			if (key in kept) useDirectMemory.setState({ kept: without(kept, key) });
		},
		onChange: onKeptPosts,
		// Every window watches the server and hears from it at once, so each
		// would ask for every post. One that finds another at it goes on.
		alone: async <T>(work: () => Promise<T>): Promise<T | undefined> => {
			const locks = globalThis.navigator?.locks;
			if (!locks) return work();
			return locks.request(
				`dure:kept-posts:${profile}`,
				{ ifAvailable: true },
				(lock): Promise<T> | undefined => (lock ? work() : undefined),
			);
		},
	};
}

/** Calls `listener` each time one of those posts changed, in any window. */
export const onKeptPosts = (listener: () => void): (() => void) =>
	useDirectMemory.subscribe((state, before) => {
		if (state.kept !== before.kept) listener();
	});

export const rememberedServers = (): readonly string[] => Object.keys(useDirectMemory.getState().servers);

export function rememberServer(profile: string): void {
	if (useDirectMemory.getState().servers[profile]) return;
	useDirectMemory.setState(({ servers }) => ({ servers: { ...servers, [profile]: true } }));
}

/** Lets go of every server but `there`: its connection was removed. */
export function forgetServers(there: ReadonlySet<string>): void {
	const { servers, kept } = useDirectMemory.getState();
	const stays = (profile: string) => there.has(profile) || profile === LOCAL_BACKEND_PROFILE;
	const left = {
		servers: Object.entries(servers).filter(([profile]) => stays(profile)),
		kept: Object.entries(kept).filter(([, { profile }]) => stays(profile)),
	};
	if (left.servers.length === Object.keys(servers).length && left.kept.length === Object.keys(kept).length) return;
	useDirectMemory.setState({ servers: Object.fromEntries(left.servers), kept: Object.fromEntries(left.kept) });
}
