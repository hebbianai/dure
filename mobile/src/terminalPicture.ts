/**
 * A terminal as it last looked. A swipe from it to the Work list lets go of
 * the terminal, and the list stands over its picture; a swipe back shows the
 * picture until the terminal attached again draws its first rows. Nothing in
 * it takes a press but the header it stands under while that attach runs.
 */
interface Picture {
	readonly key: string;
	readonly page: HTMLElement;
	/** The terminal's own header. */
	readonly header: HTMLElement;
	/** Where its rows were scrolled to: a node loses that as it moves. */
	readonly scroll: { readonly scrollTop: number; readonly scrollLeft: number };
}

const headerOf = (page: HTMLElement) => page.querySelector<HTMLElement>(":scope > .session__header");
const rowsOf = (page: HTMLElement) => page.querySelector<HTMLElement>(".session__terminal");

export function createTerminalPicture() {
	let live: { readonly key: string; readonly page: HTMLElement } | undefined;
	let picture: Picture | undefined;
	return {
		/** The screen of the terminal `key` was drawn. */
		drawn(key: string, page: HTMLElement): void {
			live = { key, page };
			picture = undefined;
		},
		/** The terminal is let go of: its picture is `kept`, or nothing is. */
		left(kept: boolean): void {
			const header = kept && live ? headerOf(live.page) : undefined;
			const { scrollTop = 0, scrollLeft = 0 } = (live && rowsOf(live.page)) ?? {};
			picture = live && header ? { ...live, header, scroll: { scrollTop, scrollLeft } } : undefined;
			live = undefined;
		},
		/** The picture of `key`, under `header` or its own; one of another is let go. */
		of(key: string, header?: HTMLElement): HTMLElement | undefined {
			if (picture?.key !== key) picture = undefined;
			if (!picture) return undefined;
			const { page, header: own } = picture;
			const shown = headerOf(page);
			const next = header ?? own;
			if (shown !== next) shown?.replaceWith(next);
			for (const part of page.children) (part as HTMLElement).inert = part !== next;
			return page;
		},
		/** Lays the picture of `key` over `host` in `stage` until rows are drawn there. */
		cover(key: string, stage: HTMLElement, host: HTMLElement): void {
			const rows = picture?.key === key ? rowsOf(picture.page) : undefined;
			if (!picture || !rows) return;
			const { scroll } = picture;
			rows.classList.add("session__terminal--picture");
			rows.inert = true;
			stage.append(rows);
			queueMicrotask(() => Object.assign(rows, scroll));
			const drawn = new MutationObserver(() => {
				if (!host.querySelector(".terminal-viewport-row")) return;
				drawn.disconnect();
				rows.remove();
			});
			drawn.observe(host, { childList: true, subtree: true });
		},
	};
}
