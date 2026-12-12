import { type RefObject, useLayoutEffect, useState } from "react";

/** Whether an element takes up room on screen now: false while it, or a
 * parent, is not displayed, such as a view a side panel takes the place of.
 * It follows size changes, so a window made narrower is read too. */
export function useElementShown(ref: RefObject<Element | null>): boolean {
	const [shown, setShown] = useState(true);
	useLayoutEffect(() => {
		const element = ref.current;
		if (!element || typeof ResizeObserver === "undefined") return;
		const read = () => {
			const box = element.getBoundingClientRect();
			setShown(box.width > 0 && box.height > 0);
		};
		read();
		const observer = new ResizeObserver(read);
		observer.observe(element);
		return () => observer.disconnect();
	}, [ref]);
	return shown;
}
