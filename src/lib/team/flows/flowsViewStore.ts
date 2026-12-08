// Which workspace flow this window shows: one dialog at a time, opened from
// the workspace menu, the start screen or a row beside the workspaces. It
// says what is shown; it asks and keeps nothing else.
import { create } from "zustand";
import type { TeamInviteRole } from "@/lib/team/flows/flowsModel";
import type { OrganizationId } from "@/lib/team/teamModel";

export type TeamFlowDialog =
	| { kind: "create" }
	/** A join this app runs, or a new one from a link. */
	| { kind: "join"; join?: string }
	| { kind: "invite"; organization: OrganizationId; role?: TeamInviteRole }
	| { kind: "waiting"; organization: OrganizationId };

interface TeamFlowsViewState {
	dialog: TeamFlowDialog | null;
	/** Requests whose answer lives only in the open dialog and would be lost
	 * if it closed: a create (its client id and next step) and a new invite
	 * (its one-time link). `TeamFlowDialog` keeps the dialog while one runs. */
	holding: number;
	open(dialog: TeamFlowDialog): void;
	close(): void;
	/** Shows `next` in place of `shown`, if `shown` is still what is shown:
	 * a request's answer follows the dialog that sent it and never takes
	 * over one opened since. */
	replace(shown: TeamFlowDialog | null, next: TeamFlowDialog): void;
	hold(): void;
	release(): void;
}

export const useTeamFlowsView = create<TeamFlowsViewState>((set) => ({
	dialog: null,
	holding: 0,
	open: (dialog) => set({ dialog }),
	close: () => set({ dialog: null }),
	replace: (shown, next) =>
		set((state) => (state.dialog === shown ? { dialog: next } : state)),
	hold: () => set((state) => ({ holding: state.holding + 1 })),
	release: () => set((state) => ({ holding: Math.max(0, state.holding - 1) })),
}));
