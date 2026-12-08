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
	 * (its one-time link). While one runs the dialog stays. Each ends when
	 * the person answers the OS prompt and the host answers within the
	 * contract's deadlines, so the hold ends too. */
	holding: number;
	open(dialog: TeamFlowDialog): void;
	close(): void;
	/** Shows a join started from the new-join form, if that form is still
	 * what is shown; a join keeps going, and listed, either way. */
	showJoin(join: string): void;
	hold(): void;
	release(): void;
}

export const useTeamFlowsView = create<TeamFlowsViewState>((set) => ({
	dialog: null,
	holding: 0,
	open: (dialog) => set({ dialog }),
	close: () => set((state) => (state.holding > 0 ? state : { dialog: null })),
	showJoin: (join) =>
		set((state) =>
			state.dialog?.kind === "join" && state.dialog.join === undefined
				? { dialog: { kind: "join", join } }
				: state,
		),
	hold: () => set((state) => ({ holding: state.holding + 1 })),
	release: () => set((state) => ({ holding: Math.max(0, state.holding - 1) })),
}));
