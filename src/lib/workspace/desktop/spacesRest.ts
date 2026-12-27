/**
 * Which Spaces of this window have let go of their terminals, and which one a
 * pane command asked to take them back for a moment. WorkspaceDeck decides who
 * rests and says so here; a command only asks, and never brings a Space to the
 * front.
 */
import { create } from "zustand";

/** How long Work stands in front before the Spaces behind it let go of their
 * terminals. Going to Work for a look and back costs no new attachments. */
export const SPACES_REST_DELAY_MS = 30_000;

/** How long a Space a pane command woke keeps its terminals after the last
 * command to it. */
export const SPACE_WAKE_MS = 30_000;

interface SpacesRest {
	readonly resting: readonly string[];
	readonly awake: readonly string[];
}

export const useSpacesRest = create<SpacesRest>()(() => ({
	resting: [],
	awake: [],
}));

const wakeTimers = new Map<string, ReturnType<typeof setTimeout>>();

export function publishRestingSpaces(resting: readonly string[]): void {
	useSpacesRest.setState({ resting });
}

/** Gives a resting Space its terminals back for a while. False when it wasn't
 * resting: whatever its pane lacks, waiting for it brings nothing. */
export function wakeRestingSpace(spaceId: string): boolean {
	const { resting, awake } = useSpacesRest.getState();
	const woken = awake.includes(spaceId);
	if (!woken && !resting.includes(spaceId)) return false;
	clearTimeout(wakeTimers.get(spaceId));
	wakeTimers.set(
		spaceId,
		setTimeout(() => {
			wakeTimers.delete(spaceId);
			useSpacesRest.setState((state) => ({
				awake: state.awake.filter((id) => id !== spaceId),
			}));
		}, SPACE_WAKE_MS),
	);
	if (!woken) useSpacesRest.setState({ awake: [...awake, spaceId] });
	return true;
}
