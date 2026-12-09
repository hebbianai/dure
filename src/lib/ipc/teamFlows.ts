// The join half of the workspace flows over the device client's join
// commands (`src-tauri/src/team/join_commands.rs` for an owner,
// `joiner_commands.rs` for a joiner). Every call is the `team` plugin's.
// Rust keeps the record, draws the randoms, signs, asks the system's prompt
// and checks everything a host sends; what comes back here is read by
// `joinFlows.ts` and trusted no further than that.
import { invoke } from "@tauri-apps/api/core";
import type { TeamJoinCalls } from "@/lib/team/flows/joinFlows";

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
