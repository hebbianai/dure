import type { SshAddress } from "@/lib/ssh/sshAddress";

/** A password or key kept on this computer for a project (#4625): what is
 * told of it, never the value. */
export interface KeptValue {
	id: string;
	label: string;
	project: string;
	/** When it was last given and to whom. Whether a command then used it is
	 * the card's to say. */
	lastGiven?: { atMs: number; agent: string };
	/** Forgotten, and its value could not be removed yet. */
	removing?: true;
	computer?: string;
	server?: SshAddress;
	localDeleted?: boolean;
	profile?: string;
	profileGone?: boolean;
	/** Latest possible remote use while a removal awaits confirmation. */
	pendingUntilMs?: number;
}

/** What the person gives: a typed value, one to keep too under the label
 * `keep`, or the kept value `entry`; the last two for the agent only while it
 * is in `project`, as the person was shown. */
export type GivenSecret = string | ({ project: string } & ({ value: string; keep: string } | { entry: string }));

export interface ServerCard {
	conversation: string;
	message: string;
	seq: number;
	agent: string;
	label: string;
	name: string;
	command: string;
	folder: string;
}

export type ServerAction = { inspect: Record<string, never> } | { takeBack: Record<string, never> }
	| { give: { value: GivenSecret; submissionId: string; latestStartMs: number } };
