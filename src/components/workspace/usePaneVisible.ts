import type { IDockviewPanelProps } from "dockview-react";
import { useEffect, useState } from "react";

/** Whether a pane is its group's shown tab. A background tab stays mounted
 * while hidden; work that only serves what is seen waits for it. Whether
 * its Space is the one on screen is `useWorkspaceRuntimeActive`. */
export function usePaneVisible(api: IDockviewPanelProps["api"]): boolean {
	const [visible, setVisible] = useState(api.isVisible);
	useEffect(() => {
		setVisible(api.isVisible);
		const subscription = api.onDidVisibilityChange(({ isVisible }) =>
			setVisible(isVisible),
		);
		return () => subscription.dispose();
	}, [api]);
	return visible;
}
