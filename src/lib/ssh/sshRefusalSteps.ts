import type { SshRefusalView } from "@/lib/ssh/sshHostRefusal";
import { createBroadcast } from "@/lib/state/broadcast";

/** A refusal to show in full, for a report that only had room for its start. */
export interface SshRefusalSteps {
	readonly refusal: SshRefusalView;
	/** Runs when a step opened a terminal, which the dialog makes way for. */
	onLeave(): void;
}

/** Window-local, as the report that offers it is. */
export const sshRefusalSteps = createBroadcast<SshRefusalSteps>();
