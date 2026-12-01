// Open/close state for a lazily loaded overlay. Each opening is numbered, so
// an overlay keyed on that number starts clean on every open instead of
// carrying the previous one's state.

import { useCallback, useRef, useState } from "react";

export function useOverlayActivation<T extends object>(): {
	/** The latest opening and its payload; undefined while closed. */
	activation: (T & { readonly revision: number }) | undefined;
	open: (payload: T) => void;
	close: () => void;
} {
	const revision = useRef(0);
	const [activation, setActivation] = useState<T & { revision: number }>();
	const open = useCallback((payload: T) => {
		revision.current += 1;
		setActivation({ ...payload, revision: revision.current });
	}, []);
	const close = useCallback(() => setActivation(undefined), []);
	return { activation, open, close };
}
