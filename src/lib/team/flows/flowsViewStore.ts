// Which workspace flow this window shows: one dialog at a time, opened from
// the workspace menu, the start screen or a row beside the workspaces. It
// says what is shown; it asks and keeps nothing else.
import { create } from "zustand";
import type { AgentChannel, PendingAgentChannel } from "@/lib/team/agentChannels";
import type { TeamInviteRole } from "@/lib/team/flows/flowsModel";
import type { OrganizationId } from "@/lib/team/teamModel";

export type TeamFlowDialog =
	| { kind: "create" }
	| { kind: "inviteAgent"; agentId: string; agentName: string }
	| { kind: "resumeAgent"; setup: AgentChannel | PendingAgentChannel }
	/** A join this app runs, or a new one from a link. */
	| { kind: "join"; join?: string }
	| { kind: "invite"; organization: OrganizationId; role?: TeamInviteRole }
	| { kind: "waiting"; organization: OrganizationId };

interface TeamFlowsViewState {
	dialog: TeamFlowDialog | null;
	/** The dialog a running request holds open, because its answer lives
	 * only there: a create (its client id and next step) or a new invite
	 * (its one-time link). The hold is that dialog's alone: once another one
	 * is shown (or this one closed when the request was overdue), nothing
	 * else is held by it. */
	held: TeamFlowDialog | null;
	open(dialog: TeamFlowDialog): void;
	close(): void;
	/** Shows `next` in place of `shown`, if `shown` is still what is shown:
	 * a request's answer follows the dialog that sent it and never takes
	 * over one opened since. */
	replace(shown: TeamFlowDialog | null, next: TeamFlowDialog): void;
	/** Holds the dialog shown now, and says which one, for `release`. */
	hold(): TeamFlowDialog | null;
	release(dialog: TeamFlowDialog | null): void;
}

export const useTeamFlowsView = create<TeamFlowsViewState>((set, get) => ({
	dialog: null,
	held: null,
	open: (dialog) => set({ dialog }),
	close: () => set({ dialog: null }),
	replace: (shown, next) =>
		set((state) => (state.dialog === shown ? { dialog: next } : state)),
	hold: () => {
		const { dialog } = get();
		set({ held: dialog });
		return dialog;
	},
	release: (dialog) =>
		set((state) =>
			dialog !== null && state.held === dialog ? { held: null } : state,
		),
}));
