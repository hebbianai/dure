import type { GivenSecret, KeptChoices, TeamHeldSecret, TeamNotice } from "@/lib/team/teamModel";

/** The login and project checked when opening a server form. */
export interface ServerProject {
	computer: string;
	project: string;
	kept?: KeptChoices;
}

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

export interface ServerPreview {
	server?: ServerProject;
	notice?: TeamNotice;
	nowMs: number;
	binding: string;
	ready: boolean;
	held?: TeamHeldSecret;
}

export type ServerOnce = (card: ServerCard, action: ServerAction, binding?: string) => Promise<ServerPreview>;
