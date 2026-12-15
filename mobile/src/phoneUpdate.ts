/**
 * When this phone should be updated (#1923).
 *
 * A paired computer's hub states the newest phone feature it serves
 * (`NEWEST_PHONE_FEATURE` in `dure_hub_protocol::hello`). The phone's Rust
 * half passes that number on only while it is newer than this version shows,
 * as `newer_phone_feature`. What is out of date is this phone, so Home says
 * it in one quiet line however many computers are ahead, naming them. The
 * person may put the line away; it comes back when one of them serves
 * something newer again, naming only those. A computer that predates the
 * number says nothing, so the phone stays quiet there too. Where the phone
 * updates from a store, the line also waits until the store lists a newer
 * version (`appStore.ts`), so it never points at an update that isn't there.
 *
 * A computer whose list this version can't read at all (`unreadHubs`) shows
 * nothing of its own, so the line says that instead, for those computers. It
 * neither waits for the store nor goes away: it is why the computer is
 * missing from Home. Its Update waits for the store like the rest
 * (`renderPhoneUpdateLine`).
 */

import { type PhoneUpdateSource, waitsForStore } from "./appStore";
import type { UnreadHubs } from "./hubs";

const STORAGE_KEY = "dure.phoneUpdate.v1";

/** A paired computer as far as this reads it: its `HubSessions`. */
interface AnsweredComputer {
	readonly hubId: string;
	readonly hubLabel: string;
	readonly newerPhoneFeature?: number;
}

/** A computer that has features this version of Dure can't show. */
interface ComputerAhead {
	readonly hubId: string;
	readonly computer: string;
	/** The newest phone feature it serves: what putting the line away is kept against. */
	readonly feature: number;
}

/**
 * Home's one line: the computers it names, by name, never empty. `features`:
 * they have features this version can't show; `unreadable`: their lists are
 * in a newer format than it reads.
 */
export type PhoneUpdateNotice =
	| { readonly kind: "features"; readonly computers: readonly ComputerAhead[] }
	| {
			readonly kind: "unreadable";
			readonly computers: readonly Omit<ComputerAhead, "feature">[];
	  };

/** The line the person may put away. */
export type DismissiblePhoneUpdate = Extract<PhoneUpdateNotice, { kind: "features" }>;

/** The newest phone feature the person put away, by computer. */
type Dismissed = Readonly<Record<string, number>>;

function loadDismissed(storage: Pick<Storage, "getItem">): Dismissed {
	try {
		const value: unknown = JSON.parse(storage.getItem(STORAGE_KEY) ?? "null");
		if (!value || typeof value !== "object" || Array.isArray(value)) return {};
		return Object.fromEntries(
			Object.entries(value).filter(([, feature]) => Number.isInteger(feature)),
		);
	} catch {
		return {};
	}
}

/**
 * The line, if it stands. While a computer's list can't be read: those
 * computers. Otherwise the computers that serve a phone feature newer than
 * this version shows and newer than the one the person put away for each, by
 * name, once `source` has a newer version or has no store to wait for. The
 * order stays put while their answers come in one by one.
 */
export function phoneUpdateNotice(
	hubs: readonly AnsweredComputer[],
	outdated: UnreadHubs["outdated"],
	source: PhoneUpdateSource,
	storage: Pick<Storage, "getItem"> = localStorage,
): PhoneUpdateNotice | undefined {
	if (outdated.length > 0) {
		const computers = outdated.map(({ hubId, hubLabel }) => ({ hubId, computer: hubLabel }));
		return { kind: "unreadable", computers };
	}
	if (waitsForStore(source)) return undefined;
	const dismissed = loadDismissed(storage);
	const computers = hubs
		.flatMap((hub) => {
			const feature = hub.newerPhoneFeature;
			return feature !== undefined && feature > (dismissed[hub.hubId] ?? 0)
				? [{ hubId: hub.hubId, computer: hub.hubLabel, feature }]
				: [];
		})
		.sort(
			(left, right) =>
				left.computer.localeCompare(right.computer, "ko") ||
				left.hubId.localeCompare(right.hubId, "ko"),
		);
	return computers.length > 0 ? { kind: "features", computers } : undefined;
}

/** The line's words, by kind and by how many computers it names. */
const MESSAGES = {
	features: {
		one: "home.phoneUpdate.one",
		two: "home.phoneUpdate.two",
		many: "home.phoneUpdate.many",
	},
	unreadable: {
		one: "home.phoneUpdate.unreadable.one",
		two: "home.phoneUpdate.unreadable.two",
		many: "home.phoneUpdate.unreadable.many",
	},
} as const;

/**
 * What the line says, as a message and its values: one computer by name, two
 * by both names, and more by the first name and how many others.
 */
export function phoneUpdateMessage({ kind, computers }: PhoneUpdateNotice): {
	readonly id: string;
	readonly values: Readonly<Record<string, string | number>>;
} {
	const messages = MESSAGES[kind];
	const [first, second] = computers;
	if (!second) return { id: messages.one, values: { computer: first.computer } };
	if (computers.length === 2)
		return {
			id: messages.two,
			values: { first: first.computer, second: second.computer },
		};
	return {
		id: messages.many,
		values: { computer: first.computer, others: computers.length - 1 },
	};
}

/** Puts the line away for every computer it names, each until it serves a newer phone feature. */
export function savePhoneUpdateDismissal(
	notice: DismissiblePhoneUpdate,
	storage: Pick<Storage, "getItem" | "setItem"> = localStorage,
): void {
	const putAway = Object.fromEntries(
		notice.computers.map(({ hubId, feature }) => [hubId, feature]),
	);
	try {
		storage.setItem(STORAGE_KEY, JSON.stringify({ ...loadDismissed(storage), ...putAway }));
	} catch {
		// The line comes back on the next draw; nothing else depends on it.
	}
}
