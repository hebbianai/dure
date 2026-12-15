import { useEffect, useRef } from "react";

/** Calls `onShown` when the caller starts showing `view`: as it mounts and
 * whenever `view` changes. No call while `onShown` is undefined. */
export function useOnShown(onShown: (() => void) | undefined, view: string) {
	const latest = useRef(onShown);
	latest.current = onShown;
	useEffect(() => {
		latest.current?.();
	}, [view]);
}
