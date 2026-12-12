// The join half of the workspace flows over the device client's join
// commands (`src-tauri/src/team/join_commands.rs` for an owner,
// `joiner_commands.rs` for a joiner). Every call is the `team` plugin's.
// Rust keeps the record, draws the randoms, signs, asks the system's prompt
// and checks everything a host sends; what comes back here is read by
// `joinFlows.ts` and trusted no further than that.
import { invoke } from "@tauri-apps/api/core";
import { hubDevices } from "@/lib/ipc/system";
import { hubTeamSpace } from "@/lib/ipc/teamClient";
import type { TeamJoinCalls } from "@/lib/team/flows/joinFlows";
import type { TeamWorkspaceCalls } from "@/lib/team/flows/workspaceHalf";

const call = (command: string, args?: Record<string, unknown>) =>
	invoke<unknown>(`plugin:team|${command}`, args);

export function createTauriJoinCalls(): TeamJoinCalls {
	return {
		invite: (organization, role, conversations) =>
			call("invite", { organization, role, conversations }),
		invites: (organization) => call("invites", { organization }),
		cancelInvite: (organization, key) =>
			call("cancel_invite", { organization, key }),
		waiting: (organization) => call("waiting", { organization }),
		admit: (organization, principal) =>
			call("admit", { organization, principal }),
		refuse: (organization, principal) =>
			call("refuse", { organization, principal }),
		readLink: (link) => call("read_link", { link }),
		join: (link, displayName) => call("join", { link, displayName }),
		joins: () => call("joins"),
		confirmMatch: (join) => call("confirm_match", { join }),
		cancelJoin: (join) => call("cancel_join", { join }),
		dismissJoin: (join) => call("dismiss_join", { join }),
	};
}

/** The workspace half's calls: founding, listing and deleting what this
 * computer's hub hosts are the app's native commands (`hub_team_*`, never a
 * window's backend request); removing and leaving are the `team` plugin's. */
export function createTauriWorkspaceCalls(): TeamWorkspaceCalls {
	return {
		create: (name, displayName) => invoke<unknown>("hub_team_create", { name, displayName }),
		hosted: () => invoke<unknown>("hub_team_list"),
		deleteHosted: (organization) => invoke<unknown>("hub_team_delete", { organization }),
		freeze: (organization) => invoke<unknown>("hub_team_freeze", { organization }),
		unfreeze: (organization) => invoke<unknown>("hub_team_unfreeze", { organization }),
		removeMember: (organization, principal) =>
			call("remove_member", { organization, principal }),
		leave: (organization) => call("leave", { organization }),
		phones: () => hubDevices(),
		forgettable: () => invoke<unknown>("hub_team_forgettable"),
		forget: (organization) => invoke<unknown>("hub_team_forget", { organization }),
		space: () => hubTeamSpace(),
	};
}
