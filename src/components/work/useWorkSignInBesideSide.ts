import { useEffect, useLayoutEffect, useRef } from "react";
import { useWorkSignIn } from "@/components/work/useWorkSignIn";
import { useWorkSideStore } from "@/lib/work/workSideStore";

/** What the column draws beside the conversation of `rowKey`. */
export interface WorkSideDrawn {
	readonly rowKey: string;
	/** Its side panel is drawn, opened by the person or by `dialog`. */
	readonly sideOpen: boolean;
	/** The question in the agent's terminal that opens the panel by itself. */
	readonly dialog?: string;
}

/** The sign-in of a column, which takes the place of the agent's side panel.
 * The one asked for last shows: a sign-in closes the panel and opens it again
 * on its tab once it ends or the column goes away, and a panel opened
 * meanwhile stands in front of the sign-in. */
export function useWorkSignInBesideSide({ rowKey, sideOpen, dialog }: WorkSideDrawn) {
	const openedByPerson = useWorkSideStore((state) => state.byRow.get(rowKey)?.open ?? false);
	// What asks for a sign-in can hold on to an earlier render's way to it.
	const drawn = useRef({ sideOpen, dialog });
	useLayoutEffect(() => {
		drawn.current = { sideOpen, dialog };
	}, [sideOpen, dialog]);
	const reopen = useRef<() => void>(undefined);
	const giveBack = useRef(() => {
		reopen.current?.();
		reopen.current = undefined;
	});
	const signIn = useWorkSignIn(() => {
		if (!drawn.current.sideOpen) return;
		const { byRow, previewByRow, close, openTab, openFilePreview } = useWorkSideStore.getState();
		const side = byRow.get(rowKey);
		const tab = side?.open ? side.tab : "work";
		const preview = tab === "files" ? previewByRow.get(rowKey) : undefined;
		close(rowKey, drawn.current.dialog);
		reopen.current = () => (preview ? openFilePreview(rowKey, preview) : openTab(rowKey, tab));
	});
	const underWay = signIn.panel !== undefined;
	useEffect(() => {
		if (openedByPerson) reopen.current = undefined;
	}, [openedByPerson]);
	useEffect(() => {
		if (!underWay) giveBack.current();
	}, [underWay]);
	useEffect(() => giveBack.current, []);
	return signIn;
}
