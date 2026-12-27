// What this computer's backend says of the team space, for the whole
// window: one answer, read again when it could not be given and whenever
// the switch was turned, here, in another window or from the CLI.
import type { TeamOutcome } from "@/lib/team/teamModel";

/** What the phone hub says of the team space on this computer. */
export interface TeamSpaceStatus {
	/** The person may turn team chat on and off here: Settings shows the
	 * switch. */
	offered: boolean;
	/** The team link may start: the ways in (create, join) show. */
	link: boolean;
	/** How many team organizations this computer's backend hosts. */
	hosted: number;
	/** Why this computer can't found a workspace now, when the hub says so
	 * before it is asked (`route`: phones can't reach it yet). */
	hosting?: string;
}

/** How soon the hub is asked again when it could not say, doubling up to
 * `ASK_AGAIN_MAX_MS`: a backend still coming up answers within seconds, and
 * one that does not is not asked without end. */
const ASK_AGAIN_MS = 3_000;
const ASK_AGAIN_MAX_MS = 60_000;

export interface TeamSpaceCalls<S = TeamSpaceStatus> {
	/** The hub's word; `undefined` when it could not give one, or did not
	 * answer in time. */
	read(): Promise<S | undefined>;
	turn(on: boolean): Promise<TeamOutcome>;
	/** Each time the switch was turned, or its offer changed; `off` where the
	 * news says it is off now. */
	onChange(changed: (news: { off: boolean }) => void): Promise<() => void>;
}

export interface TeamSpaceSource<S = TeamSpaceStatus> {
	subscribe(listener: () => void): () => void;
	/** Nothing until the hub said. */
	getSnapshot(): S | undefined;
	/** Keeps the answer current until the returned function is called. */
	start(): () => void;
	/** Asks again where it matters that the answer is the newest: an offer made
	 * from the CLI tells no window. */
	look(): void;
	/** Turns team chat on or off for this computer. It answers once this says
	 * how the switch stands. */
	turn(on: boolean): Promise<TeamOutcome>;
}

/** Which part of a status is its switch, and the reason a refusal gives
 * when the switch was turned off and that could not be saved. */
export interface StatusSwitch<S> {
	on(status: S): boolean;
	turned(status: S, on: boolean): S;
	unsavedOff: string;
}

/** Team chat's switch: whether the team link may start. */
const TEAM_LINK: StatusSwitch<TeamSpaceStatus> = {
	on: (status) => status.link,
	turned: (status, link) => ({ ...status, link }),
	unsavedOff: "hosting.switch_off",
};

export function createTeamSpaceSource(calls: TeamSpaceCalls): TeamSpaceSource {
	return createSwitchSource(calls, TEAM_LINK);
}

/** One status the backend keeps with a switch in it, for the whole window,
 * as `createTeamSpaceSource` keeps team chat's. */
export function createSwitchSource<S>(calls: TeamSpaceCalls<S>, field: StatusSwitch<S>): TeamSpaceSource<S> {
	let space: S | undefined;
	/** The answer held is the hub's word now, as far as this window heard. */
	let known = false;
	const listeners = new Set<() => void>();
	let newest = 0;
	let reading = false;
	/** The newest reading, until it lands. */
	let landing = Promise.resolve();
	let running = 0;
	let again: ReturnType<typeof setTimeout> | undefined;
	let wait = ASK_AGAIN_MS;
	let stop = () => {};

	const says = (answer: S) => {
		space = answer;
		for (const listener of listeners) listener();
	};
	const read = () => {
		clearTimeout(again);
		again = undefined;
		const mine = ++newest;
		reading = true;
		landing = calls.read().then((answer) => {
			// One that left before the switch was turned says how it was.
			if (mine !== newest) return;
			reading = false;
			if (answer === undefined) {
				// What it said before stands meanwhile.
				if (running === 0) return;
				again = setTimeout(() => void read(), wait);
				wait = Math.min(wait * 2, ASK_AGAIN_MAX_MS);
				return;
			}
			known = true;
			wait = ASK_AGAIN_MS;
			says(answer);
		});
		return landing;
	};
	const look = () => {
		if (!reading) void read();
	};
	/** Asks, unless the answer is known or on its way. */
	const ask = () => {
		if (!known) look();
	};
	const changed = () => {
		known = false;
		wait = ASK_AGAIN_MS;
		return read();
	};

	return {
		subscribe(listener) {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		getSnapshot: () => space,
		start() {
			running += 1;
			if (running === 1) {
				let ended = false;
				let unlisten = () => {};
				const listening = calls.onChange(({ off }) => {
					// Off counts at once: nothing that runs over the link, such as
					// an alert about to go out, waits for the rest to be read.
					if (off && space !== undefined && field.on(space)) says(field.turned(space, false));
					void changed();
				}).then(
					(end) => {
						if (ended) end();
						else unlisten = end;
					},
					() => {},
				);
				// Not before it listens: a change in between would be missed.
				void listening.then(() => !ended && ask());
				window.addEventListener("focus", ask);
				stop = () => {
					ended = true;
					unlisten();
					window.removeEventListener("focus", ask);
					clearTimeout(again);
					again = undefined;
				};
			}
			let left = false;
			return () => {
				if (left) return;
				left = true;
				running -= 1;
				if (running === 0) stop();
			};
		},
		look,
		async turn(on) {
			const stood = space === undefined ? undefined : field.on(space);
			const outcome = await calls.turn(on);
			// Turned off, and not saved.
			const unsaved = !outcome.taken && outcome.notice.reason === field.unsavedOff;
			// Taken, or done without being saved, it stands so from now on, and
			// the rest is read after it.
			if ((outcome.taken || unsaved) && space !== undefined) says(field.turned(space, on));
			void changed();
			if (outcome.taken) return outcome;
			// Refused, it may stand otherwise than it shows; and as it was asked
			// to, where only the answer was lost. One that stands but wasn't
			// saved says so.
			// News of it may start a newer reading meanwhile: that one tells.
			for (let waited: typeof landing | undefined; waited !== landing; ) {
				waited = landing;
				await waited;
			}
			// Only a reading does: news alone may be of an earlier turn. And only
			// where it stood otherwise: an off asked for again, to have it saved,
			// was off before.
			const now = space === undefined ? undefined : field.on(space);
			const stands = known && stood !== on && now === on && !unsaved;
			return stands ? { taken: true } : outcome;
		},
	};
}
