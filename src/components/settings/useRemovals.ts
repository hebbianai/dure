import { useCallback, useEffect, useRef, useState } from "react";
import { hubRemovals, onHubRemovals, type Removal } from "@/lib/ipc";

/** The phones and codes that are still being removed, kept current. `changed`
 *  runs whenever the app says that they may be others: so may be the phones that
 *  are paired. */
export function useRemovals(changed: () => void): {
	readonly removals: readonly Removal[];
	/** Reads them now, for a caller that can't wait for the app to say so. */
	readonly read: () => Promise<void>;
} {
	const [removals, setRemovals] = useState<readonly Removal[]>([]);
	/** The latest question: an older one's answer is not shown. */
	const asked = useRef<object | undefined>(undefined);
	const read = useCallback(async () => {
		const question = {};
		asked.current = question;
		const listed = await hubRemovals().catch((cause) => {
			console.warn("[hub] could not read the phones being removed", cause);
			return undefined;
		});
		if (listed && asked.current === question) setRemovals(listed);
	}, []);
	useEffect(() => {
		const unlisten = onHubRemovals(() => {
			void read();
			changed();
		});
		void read();
		return () => {
			asked.current = undefined;
			void unlisten.then((dispose) => dispose());
		};
	}, [changed, read]);
	return { removals, read };
}
