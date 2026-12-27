import {
	type ReleasedTerminalWatchProps,
	useReleasedTerminalWatch,
} from "@/components/terminal/useReleasedTerminalWatch";

/** Takes the place of a free terminal's view and draws nothing. */
export function ReleasedTerminalWatch(props: ReleasedTerminalWatchProps) {
	useReleasedTerminalWatch(props);
	return null;
}
