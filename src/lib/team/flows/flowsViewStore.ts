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
	/** Requests the open dialog sent that have not answered. While any
	 * runs, the dialog stays: what it answers (an invite's one-time link, a
	 * created workspace, a join) belongs to that dialog and nowhere else. */
	pending: number;
	open(dialog: TeamFlowDialog): void;
	close(): void;
	begin(): void;
	end(): void;
}

export const useTeamFlowsView = create<TeamFlowsViewState>((set) => ({
	dialog: null,
	pending: 0,
	open: (dialog) => set({ dialog }),
	close: () => set((state) => (state.pending > 0 ? state : { dialog: null })),
	begin: () => set((state) => ({ pending: state.pending + 1 })),
	end: () => set((state) => ({ pending: Math.max(0, state.pending - 1) })),
}));
