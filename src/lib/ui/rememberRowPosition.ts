/** Before the list changes, remember rows from the first one in view down.
 * Afterward, hold the first surviving row in place and report whether the
 * scroll position needed correcting. */
export function rememberRowPosition(scroll: HTMLElement, list = scroll) {
	const top = scroll.getBoundingClientRect().top;
	const shown = [...list.children].flatMap((row) => {
		const box = row.getBoundingClientRect();
		return box.bottom > top ? [{ row, top: box.top }] : [];
	});
	return () => {
		const anchor = shown.find(({ row }) => row.isConnected);
		if (!anchor) return false;
		// WebKit truncates scrollTop writes. Round the shift so removing and
		// reinserting the same fractional-height rows cancel each other out.
		const moved = Math.round(anchor.row.getBoundingClientRect().top - anchor.top);
		if (moved === 0) return false;
		scroll.scrollTop += moved;
		return true;
	};
}
