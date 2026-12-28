/**
 * A terminal as it last looked. A swipe from it to the Work list lets go of
 * the terminal, and the list stands over its picture; a swipe back shows the
 * picture until the terminal attached again draws its first rows. Nothing in
 * it takes a press but the header it stands under while that attach runs.
 */
interface Picture {
	readonly key: string | undefined;
	readonly page: HTMLElement;
	/** The terminal's own header. */
	readonly header: HTMLElement;
	/** Where its rows were scrolled to: a node loses that as it moves. */
	readonly scroll: { readonly scrollTop: number; readonly scrollLeft: number };
}

const headerOf = (page: HTMLElement) => page.querySelector<HTMLElement>(":scope > .session__header");
const rowsOf = (page: HTMLElement) => page.querySelector<HTMLElement>(".session__terminal");

export function createTerminalPicture() {
	let live: { readonly key: string | undefined; readonly page: HTMLElement } | undefined;
	let picture: Picture | undefined;
	/** The rows that lie over a terminal which has drawn none yet. */
	let laid: { readonly rows: HTMLElement; readonly scroll: Picture["scroll"]; readonly drawn: MutationObserver } | undefined;

	function lift(): void {
		laid?.drawn.disconnect();
		laid?.rows.remove();
		laid = undefined;
	}

	function lay(stage: HTMLElement): void {
		if (!laid) return;
		const { rows, scroll } = laid;
		stage.append(rows);
		queueMicrotask(() => Object.assign(rows, scroll));
	}

	return {
		/** The screen of the terminal `key` was drawn. */
		drawn(key: string | undefined, page: HTMLElement): void {
			live = { key, page };
			picture = undefined;
		},
		/** The terminal is let go of: its picture is `kept`, or nothing is. */
		left(kept: boolean): void {
			lift();
			const header = kept && live ? headerOf(live.page) : undefined;
			const { scrollTop = 0, scrollLeft = 0 } = (live && rowsOf(live.page)) ?? {};
			picture = live && header ? { ...live, header, scroll: { scrollTop, scrollLeft } } : undefined;
			live = undefined;
		},
		/** The picture of `key`, under `header` or its own; one of another is let go. */
		of(key: string | undefined, header?: HTMLElement): HTMLElement | undefined {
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
		cover(key: string | undefined, stage: HTMLElement, host: HTMLElement): void {
			if (picture?.key !== key || !picture) return;
			const rows = rowsOf(picture.page);
			if (!rows) return;
			lift();
			rows.classList.add("session__terminal--picture");
			rows.inert = true;
			const drawn = new MutationObserver(() => {
				if (host.querySelector(".terminal-viewport-row")) lift();
			});
			laid = { rows, scroll: picture.scroll, drawn };
			lay(stage);
			drawn.observe(host, { childList: true, subtree: true });
		},
		/** The terminal says why it draws none. */
		lift,
		/** The screen was drawn again before that: the picture lies in its new `stage`. */
		stay: lay,
	};
}
