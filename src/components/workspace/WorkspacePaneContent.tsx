import type { IDockviewPanelProps } from "dockview-react";
import { useEffect, useState } from "react";
import { BriefToasts } from "@/components/Toaster";
import { ShimmerMoves } from "@/components/ui/text-shimmer";
import { paneShowsOwnToasts } from "@/lib/toast";
import { PaneShownContext } from "./PaneShownContext";
import { useDockviewGroupActive } from "./useDockviewGroupActive";
import { usePaneVisible } from "./usePaneVisible";
import { useWorkspaceRuntimeActive } from "./WorkspaceRuntimeContext";

/** Whether the pane is wide enough for a column of its own, as it is resized. */
function usePaneShowsOwnToasts(api: IDockviewPanelProps["api"]): boolean {
	const [shows, setShows] = useState(() => paneShowsOwnToasts(api.width));
	useEffect(() => {
		setShows(paneShowsOwnToasts(api.width));
		const subscription = api.onDidDimensionsChange(({ width }) =>
			setShows(paneShowsOwnToasts(width)),
		);
		return () => subscription.dispose();
	}, [api]);
	return shows;
}

/** The pane's own toast column, mounted only while the pane can be seen: a
 * background tab in a group and a pane on a warm or frozen desktop stay
 * mounted while hidden, and a column there would claim the pane's toasts
 * into a place nobody is looking (landing review 2026-09-13). Nor does a pane
 * too narrow to show a toast whole mount one: its words came apart letter by
 * letter (#3635). Unmounted, the claim is released and those toasts fall back
 * to the workspace column. */
function PaneToastColumn({ api }: { api: IDockviewPanelProps["api"] }) {
	const visible = usePaneVisible(api);
	const desktopActive = useWorkspaceRuntimeActive();
	const wide = usePaneShowsOwnToasts(api);
	if (!visible || !desktopActive || !wide) return null;
	return (
		<BriefToasts paneId={api.id} className="absolute inset-x-0 bottom-4" />
	);
}

/** Tells what is in the pane when its tab is hidden, and reaches only what
 * asks, as the shimmer does. */
function PaneShown({
	api,
	children,
}: {
	api: IDockviewPanelProps["api"];
	children: React.ReactNode;
}) {
	return (
		<PaneShownContext.Provider value={usePaneVisible(api)}>
			{children}
		</PaneShownContext.Provider>
	);
}

/** Lets the working line's light move only in the pane in focus. A change of
 * focus reaches the shimmering lines alone, not the pane around them. */
function PaneShimmer({
	api,
	children,
}: {
	api: IDockviewPanelProps["api"];
	children: React.ReactNode;
}) {
	return (
		<ShimmerMoves value={useDockviewGroupActive(api)}>{children}</ShimmerMoves>
	);
}

/** Activate even panes whose content cannot focus (empty selectors, failed
 * connections). Capture runs before content can stop propagation; leave an
 * already-active pane mounted so WebKit can deliver the click. */
export function activateOnPointerDown<P extends IDockviewPanelProps>(
	Component: React.FunctionComponent<P>,
): React.FunctionComponent<P> {
	const Activatable = (props: P) => (
		<div
			className="relative h-full min-h-0 min-w-0"
			onPointerDownCapture={() => {
				// The clicked pane is already visible. Reopening it detaches its DOM
				// during pointerdown, cancelling WebKit's click and outside dismissal.
				if (!props.api.isActive) props.api.group.api.setActive();
			}}
		>
			<PaneShimmer api={props.api}>
				<PaneShown api={props.api}>
					<Component {...props} />
				</PaneShown>
			</PaneShimmer>
			{/* The pane's own toast column: a report made in this pane lands at
          this pane's bottom edge, not the workspace's. */}
			<PaneToastColumn api={props.api} />
		</div>
	);
	Activatable.displayName = `Activatable(${Component.displayName ?? Component.name ?? "Pane"})`;
	return Activatable;
}
