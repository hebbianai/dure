import type { PendingApproval } from "@/lib/agents/approvalRequest";
import type { AgentHostWait } from "@/lib/agents/inputReason";
import { HUB_AGENT_SETTING_KINDS } from "@/lib/hub/agentSettingWire";
import {
	type CatalogDisplayState,
	catalogDisplayState,
} from "@/lib/hub/catalogDisplayState";
import type { SpacesFacetSource } from "@/lib/spaces/spacesViewProjection";

/** The catalog's account line. Mirrors `SessionAccountSummary` in the hub
 * protocol; the phone reads this type too, so it stays free of desktop state. */
export interface SessionAccountSummary {
	/** Absent: the provider's default account, which the phone names itself. */
	readonly label?: string;
	/** A switch queued behind the running turn. */
	readonly pending?: { readonly label?: string };
}

/** Desktop-owned row presentation carried by the live catalog, never the
 * phone's durable placement cache. Missing observations stay missing. */
export interface SessionPresentation
	extends Omit<
			SpacesFacetSource,
			"desktopId" | "desktopName" | "branch" | "displayState"
		>,
		CatalogDisplayState {
	readonly pinned?: boolean;
	readonly detail?: string;
	readonly git?: {
		readonly ahead: number;
		readonly behind: number;
		readonly committed: number;
		readonly worktree: number;
	};
	/** Present only when the phone may read and switch this session's account. */
	readonly account?: SessionAccountSummary;
	/** The approval the agent waits on, while the Host carries what its
	 * provider asks (`pendingApproval`): the wait `displayState: "blocked"`
	 * names, with the attention id an answer quotes. */
	readonly approval?: PendingApproval;
	/** The person muted this agent's notifications, here or from the phone
	 * (`agentNotificationMute.ts`). The phone sends no local alert for it;
	 * the desktop already sends it no push. Absent means not muted. */
	readonly notificationsMuted?: boolean;
	/** The Agent the row shows. The phone keys who manages whom by it, so it
	 * never rebuilds this desktop's row keys. Absent for a row that is no
	 * Agent. */
	readonly agentId?: string;
	/** The setting kinds the phone may change on that Agent
	 * (`agentSettingWire.ts`). Words, since a phone may meet a newer
	 * desktop's kind; absent for a row that is no Agent and from older
	 * desktops. */
	readonly agentSettings?: readonly string[];
	/** Its display manager when that is an Agent, from the one relation owner
	 * (`agentRelations.ts`). Absent when no fact names one: the phone then
	 * lists the agent at the top level. */
	readonly managerAgentId?: string;
	/** Its display manager when that is a plain shell row, by the Hmux
	 * Session the phone keys that row by. At most one of the two is set. */
	readonly managerSessionId?: string;
	/** When the Agent's backend continues it by itself after its usage
	 * limit resets, while recovery waits for that: the backend's own wait
	 * (`agent_recovery.waits`), not a row's words. The phone reads it with
	 * the shared needs-person and row rules, as the desktop does. Absent
	 * while no wait is known. */
	readonly continuesAtMs?: number;
	/** The Agent reads connecting because its backend's recovery is moving
	 * its expired sign-in to another account, as the desktop's attention
	 * watcher resolved it. The phone's rows say so with the shared row rule.
	 * Absent otherwise and from older desktops. */
	readonly switchingAccount?: true;
	/** The agent waits on a dialog its program shows in its terminal, which
	 * its provider never asked about (the Host's `input_required` with the
	 * reason `terminal_dialog`). It is answered in that terminal, not with a
	 * reply. Absent otherwise and from older desktops. */
	readonly terminalDialog?: true;
	/** How many messages unsent text at the agent's prompt holds, while the
	 * Host waits on the person for that (`input_required` with the reason
	 * `held_prompts`). Only the person can send or clear that text, in the
	 * terminal; a reply would be held too. Absent otherwise and from older
	 * desktops. */
	readonly heldPrompts?: number;
}

/** The Agent a row shows and who manages it, as the relation owner says. */
export type SessionAgentRelation = Pick<
	SessionPresentation,
	"managerAgentId" | "managerSessionId"
> & { readonly agentId: string };

export function sessionPresentation(
	row: SpacesFacetSource & {
		readonly detail?: string;
		readonly pinned?: boolean;
		readonly approval?: PendingApproval;
		readonly notificationsMuted?: boolean;
		readonly continuesAtMs?: number;
		readonly switchingAccount?: boolean;
		readonly hostWait?: AgentHostWait;
	},
	git?: {
		readonly ahead: number;
		readonly behind: number;
		readonly committed: { readonly files: number };
		readonly worktree: { readonly files: number };
	},
	account?: SessionAccountSummary,
	relation?: SessionAgentRelation,
): SessionPresentation {
	return {
		pinned: row.pinned,
		activityAt: row.activityAt,
		...catalogDisplayState(row.displayState),
		projectId: row.projectId,
		projectName: row.projectName,
		cwd: row.cwd,
		kind: row.kind,
		hostId: row.hostId,
		hostLabel: row.hostLabel,
		provider: row.provider,
		detail: row.detail,
		...(git
			? {
					git: {
						ahead: git.ahead,
						behind: git.behind,
						committed: git.committed.files,
						worktree: git.worktree.files,
					},
				}
			: {}),
		...(account ? { account } : {}),
		...(row.approval ? { approval: row.approval } : {}),
		...(row.notificationsMuted ? { notificationsMuted: true } : {}),
		...(relation
			? { agentId: relation.agentId, agentSettings: HUB_AGENT_SETTING_KINDS }
			: {}),
		...(relation?.managerAgentId ? { managerAgentId: relation.managerAgentId } : {}),
		...(relation?.managerSessionId
			? { managerSessionId: relation.managerSessionId }
			: {}),
		...(row.continuesAtMs === undefined ? {} : { continuesAtMs: row.continuesAtMs }),
		...(row.switchingAccount ? { switchingAccount: true as const } : {}),
		...(row.hostWait?.reason === "terminal_dialog"
			? { terminalDialog: true as const }
			: {}),
		...(row.hostWait?.reason === "held_prompts"
			? { heldPrompts: row.hostWait.count }
			: {}),
	};
}
