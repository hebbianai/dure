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
	open(dialog: TeamFlowDialog): void;
	close(): void;
}

export const useTeamFlowsView = create<TeamFlowsViewState>((set) => ({
	dialog: null,
	open: (dialog) => set({ dialog }),
	close: () => set({ dialog: null }),
}));
