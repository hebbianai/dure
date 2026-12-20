import { useLayoutEffect } from "react";
import { pageWork } from "@/lib/workspace/performance/pageWork";

export function useSurfaceCommit(
	surface: Extract<keyof typeof pageWork.counts, `commit.${string}`>,
) {
	useLayoutEffect(() => {
		pageWork.counts[surface]++;
	});
}

export function useMountedCount(
	name: keyof typeof pageWork.current,
	count = 1,
) {
	useLayoutEffect(() => {
		pageWork.current[name] += count;
		return () => {
			pageWork.current[name] -= count;
		};
	}, [name, count]);
}
