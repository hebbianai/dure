import { useEffect, useState } from "react";
import { hubHostState, onHubHostState } from "@/lib/ipc";
import { type HubHostState, IN_APP_HOST } from "./hostState";

/**
 * Where this app's phone connection lives, kept current. Until the first read
 * answers, and if it fails, the app hosts as it always has.
 */
export function useHubHostState(): HubHostState {
	const [state, setState] = useState<HubHostState>(IN_APP_HOST);
	useEffect(() => {
		let alive = true;
		// A change that arrives while the first read is in flight is newer
		// than what that read returns.
		let changed = false;
		const unlisten = onHubHostState((next) => {
			changed = true;
			if (alive) setState(next);
		});
		void hubHostState()
			.then((first) => {
				if (alive && !changed) setState(first);
			})
			.catch(() => {});
		return () => {
			alive = false;
			void unlisten.then((dispose) => dispose());
		};
	}, []);
	return state;
}
