// This computer's personal workspace (#2651), for the whole window: always
// used while this computer's backend hosts and has founded it, without a
// switch. Retries with backoff while the backend is coming up, polls quietly
// while the workspace has not been founded yet, and stops once open or against
// an older backend that does not host kept personal messages.
import { type PersonalSpaceStatus, personalSpace as readPersonalSpace } from "@/lib/ipc/personalWorkspace";
import { onLocalBackendUp } from "@/lib/platform/previousBackend";
import type { PersonalWorkspaceFacts } from "@/lib/team/client/personalTeamClient";

/** Backoff while the backend cannot answer yet (e.g. still starting). */
const ASK_AGAIN_MS = 3_000;
const ASK_AGAIN_MAX_MS = 60_000;
/** Poll interval while this backend keeps agent notices (`kept_notices.v1`)
 * and nothing has founded the workspace yet. */
export const PERSONAL_EMPTY_POLL_MS = 10_000;

export interface PersonalSpaceSource {
	subscribe(listener: () => void): () => void;
	/** The personal workspace once founded and open; undefined otherwise. */
	getSnapshot(): PersonalWorkspaceFacts | undefined;
	/** Keeps the workspace known until the returned function is called. */
	start(): () => void;
	/** Records an already-observed open workspace (e.g. from Work) at once. */
	opened(workspace: PersonalWorkspaceFacts): void;
}

export function createPersonalSpaceSource(
	read: () => Promise<PersonalSpaceStatus | undefined>,
	onBackendUp: (onUp: () => void) => () => void = onLocalBackendUp,
): PersonalSpaceSource {
	let workspace: PersonalWorkspaceFacts | undefined;
	/** True once the backend answered open, none, or unavailable; stops timers. */
	let settled = false;
	const listeners = new Set<() => void>();
	let newest = 0;
	let reading = false;
	let running = 0;
	let timer: ReturnType<typeof setTimeout> | undefined;
	let wait = ASK_AGAIN_MS;
	let stop = () => {};

	const clearTimer = () => {
		clearTimeout(timer);
		timer = undefined;
	};
	const notify = () => {
		for (const listener of listeners) listener();
	};
	const setWorkspace = (next: PersonalWorkspaceFacts) => {
		settled = true;
		clearTimer();
		if (workspace?.organization === next.organization && workspace?.person === next.person) return;
		workspace = { organization: next.organization, person: next.person };
		notify();
	};
	const schedule = (delayMs: number) => {
		if (running === 0) return;
		clearTimer();
		timer = setTimeout(() => {
			timer = undefined;
			void poll();
		}, delayMs);
	};
	const poll = async () => {
		clearTimer();
		const mine = ++newest;
		reading = true;
		let answer: PersonalSpaceStatus | undefined;
		try {
			answer = await read();
		} catch {
			answer = undefined;
		}
		if (mine !== newest) return;
		reading = false;
		if (answer === undefined) {
			schedule(wait);
			wait = Math.min(wait * 2, ASK_AGAIN_MAX_MS);
			return;
		}
		wait = ASK_AGAIN_MS;
		if (answer.status === "open") {
			setWorkspace(answer.workspace);
			return;
		}
		if (answer.status === "empty") {
			schedule(PERSONAL_EMPTY_POLL_MS);
			return;
		}
		// `none` or `unavailable`: stop without a retry loop.
		settled = true;
	};
	const look = () => {
		if (!reading && workspace === undefined) void poll();
	};
	const ask = () => {
		if (!settled) look();
	};
	const recheckOnUp = () => {
		if (workspace !== undefined) return;
		settled = false;
		wait = ASK_AGAIN_MS;
		void poll();
	};

	return {
		subscribe(listener) {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		getSnapshot: () => workspace,
		start() {
			running += 1;
			if (running === 1) {
				ask();
				window.addEventListener("focus", ask);
				const stopUp = onBackendUp(recheckOnUp);
				stop = () => {
					newest += 1;
					reading = false;
					wait = ASK_AGAIN_MS;
					window.removeEventListener("focus", ask);
					stopUp();
					clearTimer();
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
		opened(next) {
			newest += 1;
			reading = false;
			setWorkspace(next);
		},
	};
}

export const personalSpace = createPersonalSpaceSource(readPersonalSpace);
