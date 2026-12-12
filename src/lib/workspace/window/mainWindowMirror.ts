// What only the main window knows, held by every other window.
//
// The services that observe and recover sessions run in the main window,
// while any window may show the panes they speak of. The main window publishes
// each such fact as it changes, repeats it while it vouches for anything,
// answers a window that opens later, and withdraws it as it closes. Every
// other window holds what it hears. That ends when the main window is
// destroyed, and lapses if it stalls and its repeats stop.

import { emitTo } from "@tauri-apps/api/event";
import { disposableListener } from "@/lib/platform/disposableListener";
import { emitWhenReady, listenWhenReady } from "@/lib/platform/tauriBridge";
import {
	clearMaintenanceLaneInterval,
	setMaintenanceLaneInterval,
} from "@/lib/scheduling/maintenanceLaneInterval";

/** How long a change waits for the rest of its burst, so one publication
 * carries everything that changed together. */
export const MAIN_WINDOW_MIRROR_COALESCE_MS = 100;
/** How often the main window repeats a fact while it vouches for anything. */
export const MAIN_WINDOW_MIRROR_REPEAT_MS = 10_000;
/** How long another window holds what it heard last. The maintenance lane
 * may hold a repeat up to 60 s behind interaction in the main window; what is
 * held outlives that, then lapses. */
export const MAIN_WINDOW_MIRROR_FRESHNESS_MS = 90_000;

const MAIN_WINDOW = { kind: "WebviewWindow", label: "main" } as const;
/** Tauri's own event, delivered to every listener that targets the window. */
const WINDOW_DESTROYED_EVENT = "tauri://destroyed";

/** Another window's hold on what the main window vouches for. */
export interface MainWindowFactHolder<Fact> {
	/** Holds exactly what the latest publication names. */
	apply(fact: Fact): void;
	/** Ends the hold: nothing vouches for it any more. */
	releaseAll(): void;
}

/** One fact the main window owns, as the mirror needs to know it. */
export interface MainWindowFact<Fact> {
	/** Names the fact's events. */
	readonly event: `dure://${string}`;
	/** What this window vouches for now. */
	read(): Fact;
	/** Calls back whenever `read` may answer something else. */
	subscribe(onChange: () => void): () => void;
	/** Whether two readings vouch for the same. */
	same(left: Fact, right: Fact): boolean;
	/** Whether a reading vouches for anything, so it is worth repeating. */
	vouches(fact: Fact): boolean;
	/** What of a reading outlives the main window. */
	withdrawn(fact: Fact): Fact;
	/** A publication as another window received it, or undefined where it
	 * cannot be read whole. */
	parse(payload: unknown): Fact | undefined;
	/** Starts another window's hold. `catchUp` resolves once that window has
	 * read the durable store as it is by then. */
	hold(catchUp: () => Promise<void>): MainWindowFactHolder<Fact>;
}

/** How one fact crosses between windows. */
export interface MainWindowMirrorTransport {
	emitFact(payload: unknown): Promise<void>;
	listenFact(listener: (payload: unknown) => void): Promise<() => void>;
	/** Another window asks the main window for the fact. */
	emitRequest(): Promise<void>;
	listenRequests(listener: () => void): Promise<() => void>;
	/** Each time the main window is destroyed. */
	listenMainWindowDestroyed(listener: () => void): Promise<() => void>;
}

export interface MainWindowMirror {
	/** The main window's side: publishes the fact to every window. */
	publish(transport?: MainWindowMirrorTransport): () => void;
	/** Every other window's side: holds what the main window vouches for. */
	follow(
		catchUp: () => Promise<void>,
		transport?: MainWindowMirrorTransport,
	): () => void;
}

function tauriTransport(event: string): MainWindowMirrorTransport {
	const requestedEvent = `${event}-requested`;
	return {
		emitFact: (payload) => emitWhenReady(event, payload),
		listenFact: (listener) =>
			listenWhenReady<unknown>(event, ({ payload }) => listener(payload)),
		emitRequest: () => emitTo(MAIN_WINDOW, requestedEvent),
		listenRequests: (listener) =>
			listenWhenReady<unknown>(requestedEvent, () => listener()),
		listenMainWindowDestroyed: (listener) =>
			listenWhenReady<unknown>(WINDOW_DESTROYED_EVENT, () => listener(), {
				target: MAIN_WINDOW,
			}),
	};
}

/** The withdrawal of each fact this window publishes. */
const withdrawals = new Set<() => Promise<void>>();

/** As the main window closes, tells every other window it vouches for nothing
 * any more. A close that fails publishes again on the next change or repeat.
 * Nothing outside the main window. */
export async function withdrawMainWindowFacts(): Promise<void> {
	await Promise.all([...withdrawals].map((withdraw) => withdraw()));
}

function publishFact<Fact>(
	fact: MainWindowFact<Fact>,
	transport: MainWindowMirrorTransport,
): () => void {
	/** What the other windows were last told; absent until that reached them. */
	let published: Fact | undefined;
	let pending: ReturnType<typeof setTimeout> | undefined;
	const send = async (reading: Fact) => {
		globalThis.clearTimeout(pending);
		pending = undefined;
		published = reading;
		try {
			await transport.emitFact(reading);
		} catch {
			// The next change or repeat publishes again.
			if (published === reading) published = undefined;
		}
	};
	const schedule = () => {
		pending ??= globalThis.setTimeout(
			() => void send(fact.read()),
			MAIN_WINDOW_MIRROR_COALESCE_MS,
		);
	};
	const withdraw = () => send(fact.withdrawn(fact.read()));
	const onPageHide = () => void withdraw();
	const unsubscribe = fact.subscribe(() => {
		if (published !== undefined && fact.same(published, fact.read())) return;
		schedule();
	});
	const stopAnswering = disposableListener(transport.listenRequests(schedule));
	const repeat = setMaintenanceLaneInterval(
		() => {
			if (published === undefined || fact.vouches(fact.read())) schedule();
		},
		MAIN_WINDOW_MIRROR_REPEAT_MS,
		`main-window-mirror:${fact.event}`,
	);
	withdrawals.add(withdraw);
	window.addEventListener("pagehide", onPageHide);
	// Windows already open hear from a main window that (re)started.
	schedule();
	return () => {
		unsubscribe();
		stopAnswering();
		clearMaintenanceLaneInterval(repeat);
		window.removeEventListener("pagehide", onPageHide);
		withdrawals.delete(withdraw);
		void withdraw();
	};
}

function followFact<Fact>(
	fact: MainWindowFact<Fact>,
	catchUp: () => Promise<void>,
	transport: MainWindowMirrorTransport,
): () => void {
	const held = fact.hold(catchUp);
	let lapse: ReturnType<typeof setTimeout> | undefined;
	const release = () => {
		globalThis.clearTimeout(lapse);
		held.releaseAll();
	};
	const stopFact = disposableListener(
		transport
			.listenFact((payload) => {
				const reading = fact.parse(payload);
				if (reading === undefined) return;
				held.apply(reading);
				globalThis.clearTimeout(lapse);
				// A main window that vouches for nothing has nothing to repeat.
				if (!fact.vouches(reading)) return;
				lapse = globalThis.setTimeout(
					held.releaseAll,
					MAIN_WINDOW_MIRROR_FRESHNESS_MS,
				);
			})
			.then((unlisten) => {
				// A window opened later does not wait for the next change.
				void transport.emitRequest().catch(() => {});
				return unlisten;
			}),
	);
	// A main window that closed without its withdrawal arriving vouches for
	// nothing from that moment.
	const stopMainDestroyed = disposableListener(
		transport.listenMainWindowDestroyed(release),
	);
	return () => {
		stopFact();
		stopMainDestroyed();
		release();
	};
}

/** Carries one fact from the main window to every other window. */
export function createMainWindowMirror<Fact>(
	fact: MainWindowFact<Fact>,
): MainWindowMirror {
	const native = tauriTransport(fact.event);
	return {
		publish: (transport = native) => publishFact(fact, transport),
		follow: (catchUp, transport = native) =>
			followFact(fact, catchUp, transport),
	};
}
