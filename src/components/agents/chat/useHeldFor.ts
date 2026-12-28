import { useEffect, useState } from "react";

/** Whether `held` has been true for `ms` without a break. */
export function useHeldFor(held: boolean, ms: number): boolean {
	const [elapsed, setElapsed] = useState(false);
	useEffect(() => {
		setElapsed(false);
		if (!held) return;
		const timer = setTimeout(() => setElapsed(true), ms);
		return () => clearTimeout(timer);
	}, [held, ms]);
	return held && elapsed;
}
