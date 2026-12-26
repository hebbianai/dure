import type { TerminalPaneBindingV1 } from "@/lib/terminal/terminalBinding";
import type { SpaceRow } from "@/components/spaces/useSpaces";

/** useSpaces 행(SpaceRow)의 렌더에 필요한 부분집합 — 필드를 재선언하지 않고
 *  원본에서 골라 정의가 한 곳에 남게 한다. */
export type SpaceRowView = {
	focused?: boolean;
	panelId?: string;
	component?: string;
	path?: string;
	pinned?: boolean;
	localShellRuntime?: TerminalPaneBindingV1["runtime"];
	sourceEpoch?: string;
	sourceSessionId?: string;
	sourceWorkspaceId?: string;
	kind: SpaceRow["kind"] | "tool";
} & Pick<
	SpaceRow,
	| "key"
	| "desktopId"
	| "desktopName"
	| "title"
	| "detail"
	| "detailSource"
	| "cwd"
	| "projectId"
	| "projectName"
	| "relativePath"
	| "branch"
	| "hostId"
	| "hostLabel"
	| "hostBuild"
	| "provider"
	| "managedPromotion"
	| "displayState"
	| "hidden"
	| "notificationsMuted"
	| "unread"
	| "agentId"
	| "activityAt"
> &
	Partial<
		Pick<
			SpaceRow,
			| "computer"
			| "programStatusKind"
			| "programStatusApp"
			| "programStatusMessage"
			| "continuesAtMs"
			| "heldReason"
			| "heldAccount"
			| "switchingAccount"
			| "limitResetsAtMs"
			| "restingSinceMs"
		>
	>;

export type PaneRow = SpaceRowView &
	Partial<
		Pick<
			SpaceRow,
			| "sessionId"
			| "hmuxWorkspaceId"
			| "hmuxRuntime"
			| "hmuxSessionName"
			| "needsPerson"
		>
	>;

export interface SpaceMenuHandlers {
	onViewDiff: (key: string) => void;
	onMoveToDesktop: (key: string, desktopId: string) => void;
	onMoveToNewDesktop: (key: string) => void;
	onPromoteManaged: (key: string) => void;
	onSwitchAccount: (key: string, accountId: string | null) => void;
	onClose: (key: string) => void;
}
