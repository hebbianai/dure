import { useEffect, useRef } from "react";
import { useWorkSignIn } from "@/components/work/useWorkSignIn";
import { useWorkSideStore } from "@/lib/work/workSideStore";

/** The sign-in of the column of `rowKey`, which takes the place of the agent's
 * side panel. The one asked for last shows: a sign-in closes the panel and
 * opens it again on its tab once it ends, and a panel opened meanwhile stands
 * in front of the sign-in. */
export function useWorkSignInBesideSide(rowKey: string) {
	const sideOpen = useWorkSideStore((state) => state.byRow.get(rowKey)?.open ?? false);
	const reopen = useRef<() => void>(undefined);
	const signIn = useWorkSignIn(() => {
		const { byRow, previewByRow, close, openTab, openFilePreview } = useWorkSideStore.getState();
		const side = byRow.get(rowKey);
		if (!side?.open) return;
		const preview = side.tab === "files" ? previewByRow.get(rowKey) : undefined;
		close(rowKey);
		reopen.current = () => (preview ? openFilePreview(rowKey, preview) : openTab(rowKey, side.tab));
	});
	const underWay = signIn.panel !== undefined;
	useEffect(() => {
		if (sideOpen) reopen.current = undefined;
	}, [sideOpen]);
	useEffect(() => {
		if (underWay) return;
		reopen.current?.();
		reopen.current = undefined;
	}, [underWay]);
	return { signIn, behind: sideOpen };
}
