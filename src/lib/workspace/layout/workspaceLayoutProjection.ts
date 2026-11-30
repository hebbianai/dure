import type { DockviewApi } from "dockview-react";
import { slimGitHubIssueLayout } from "@/lib/github/githubIssuePane";
import { migrateTerminalBindingsInLayout } from "@/lib/terminal/terminalBinding";
import { pruneEmptyDockviewGroups } from "@/lib/workspace/layout/layoutLifecycle";
import { withoutMaximizedPane } from "@/lib/workspace/layout/persistedPaneLayout";
import { ungroupStackedLayout } from "@/lib/workspace/layout/stackedLayout";
import type { Agent, Project } from "@/types";

/** The state a Space's layout is read from and saved back to. */
export interface PersistedLayoutState {
	readonly layouts: Readonly<Record<string, unknown>>;
	readonly agents: readonly Agent[];
	readonly projects: readonly Project[];
	saveLayout(spaceId: string, layout: unknown): void;
}

type LayoutView = Pick<DockviewApi, "fromJSON">;
type SerializedLayout = Parameters<DockviewApi["fromJSON"]>[0];

/** How a stored layout reaches Dockview. */
export interface LayoutProjectionPolicy {
	/**
	 * Dockview already shows this Space. Panes the stored layout still holds
	 * are kept, the layout already shown is not projected again, and
	 * `projecting` holds while Dockview replays it. Otherwise Dockview is new
	 * and shows nothing yet.
	 */
	readonly live: boolean;
	/**
	 * After Dockview refuses the migrated layout: `stored-then-empty` retries
	 * the layout as stored and otherwise leaves the Space empty, giving that
	 * layout up; `report` logs and returns `failed`, so the next projection
	 * tries the same layout again.
	 */
	readonly fallback: "stored-then-empty" | "report";
}

export type LayoutProjectionOutcome =
	/** Nothing is stored for the Space. */
	| "empty"
	/** The stored layout is the one already shown. */
	| "shown"
	| "projected"
	| "failed";

interface StoredLayout {
	readonly layout: unknown;
	readonly signature: string;
}

/**
 * The form a layout is stored and compared in: repaired groups, GitHub issue
 * panes without their transcript, and no maximized pane (#392). Keeps the
 * same layout object when nothing needed to change.
 */
function storedLayout(layout: unknown): StoredLayout | undefined {
	const stored = withoutMaximizedPane(
		slimGitHubIssueLayout(pruneEmptyDockviewGroups(layout)),
	);
	return stored
		? { layout: stored, signature: JSON.stringify(stored) }
		: undefined;
}

/**
 * One Space's layout between its Dockview and the durable store. It keeps the
 * signature of the stored layout on screen, so saving an unchanged layout
 * writes nothing and projecting it again replaces no panes.
 */
export class WorkspaceLayoutProjection {
	private signature = "";
	private holding = false;
	private settleTimer: ReturnType<typeof setTimeout> | undefined;

	constructor(private readonly state: () => PersistedLayoutState) {}

	/** A live projection is replaying; its Dockview events are not edits. */
	get projecting(): boolean {
		return this.holding;
	}

	/** Save the layout Dockview shows. Returns false when it cannot be read. */
	persist(view: Pick<DockviewApi, "toJSON">, spaceId: string): boolean {
		try {
			const next = storedLayout(view.toJSON());
			if (!next || next.signature === this.signature) return true;
			this.signature = next.signature;
			this.state().saveLayout(spaceId, next.layout);
			return true;
		} catch {
			return false;
		}
	}

	/** Treat what Dockview shows as stored, so saving it unchanged writes nothing. */
	markShown(view: Pick<DockviewApi, "toJSON">): void {
		this.signature = storedLayout(view.toJSON())?.signature ?? "";
	}

	/**
	 * Project the Space's stored layout into Dockview. A stored layout that
	 * needed repair is saved in its stored form first, so the store shrinks
	 * without waiting for a layout change. Stacked panes are split into their
	 * own groups and legacy terminal bindings are migrated on the way in.
	 */
	project(
		view: LayoutView,
		spaceId: string,
		policy: LayoutProjectionPolicy,
	): LayoutProjectionOutcome {
		const state = this.state();
		const source = state.layouts[spaceId];
		const stored = storedLayout(source);
		if (!policy.live) this.signature = "";
		if (!stored) return "empty";
		if (stored.layout !== source) state.saveLayout(spaceId, stored.layout);
		if (stored.signature === this.signature) return "shown";
		const migrated = migrateTerminalBindingsInLayout(
			ungroupStackedLayout(stored.layout),
			state.agents,
			state.projects,
		);
		const attempts =
			policy.fallback === "stored-then-empty"
				? [migrated, stored.layout]
				: [migrated];
		if (!policy.live) {
			return this.replay(view, spaceId, stored, attempts, policy);
		}
		clearTimeout(this.settleTimer);
		this.holding = true;
		try {
			return this.replay(view, spaceId, stored, attempts, policy);
		} finally {
			// Dockview can deliver a renderer callback just after fromJSON;
			// keep saves and pane-close bookkeeping out through this task.
			this.settleTimer = setTimeout(() => this.settle(), 0);
		}
	}

	/** End a live projection's hold now instead of after the current task. */
	settle(): void {
		clearTimeout(this.settleTimer);
		this.settleTimer = undefined;
		this.holding = false;
	}

	private replay(
		view: LayoutView,
		spaceId: string,
		stored: StoredLayout,
		attempts: readonly unknown[],
		policy: LayoutProjectionPolicy,
	): LayoutProjectionOutcome {
		const options = policy.live ? { reuseExistingPanels: true } : undefined;
		let failure: unknown;
		for (const layout of attempts) {
			try {
				view.fromJSON(layout as SerializedLayout, options);
				this.signature = stored.signature;
				return "projected";
			} catch (error) {
				failure = error;
			}
		}
		if (policy.fallback === "report") {
			console.error(`[workspace sync:${spaceId}]`, failure);
		} else {
			// The Space starts empty and gives the stored layout up.
			this.signature = stored.signature;
		}
		return "failed";
	}
}
