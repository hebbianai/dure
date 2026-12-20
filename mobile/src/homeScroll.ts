/** This close to its top, home shows what comes in: less than a heading. */
const NEAR_TOP = 40;

/** A request's card, or a section below the requests, by its distance from the
 * top edge of home's body. */
interface Place {
	readonly name: string;
	readonly begins: number;
	readonly inView: boolean;
}

/** The places home can keep, from the top. The list orders itself anew as
 * agents work, so its rows are none, but its start is one. */
function placesIn(body: Element): Place[] {
	const view = body.getBoundingClientRect();
	return [
		...body.querySelectorAll<HTMLElement>(
			"[data-request], .talks, .finished, .home__list",
		),
	].map((element) => {
		const { top, bottom } = element.getBoundingClientRect();
		const { request } = element.dataset;
		return {
			name: request === undefined ? element.className : `request ${request}`,
			begins: top - view.top,
			inView: bottom > view.top && top < view.bottom,
		};
	});
}

const placesRead = (body: Element): Place[] =>
	placesIn(body).filter(({ inView }) => inView);

/** Puts `body` back to where the person read: it keeps its place as cards above
 * it come and go. */
function restoreReading(
	body: Element,
	scrollTop: number,
	read: readonly Place[],
): void {
	body.scrollTop = scrollTop;
	if (scrollTop < NEAR_TOP) return;
	const after = new Map(placesIn(body).map((place) => [place.name, place]));
	const kept = read.find(({ name }) => after.has(name));
	if (kept)
		body.scrollTop += (after.get(kept.name)?.begins ?? 0) - kept.begins;
	// The rest of a card that stood above what they read may go.
	const half = body.getBoundingClientRect().height / 2;
	if (kept && (kept === read[0] || kept.begins < half)) return;
	// The request they read is gone. What came into its place is read from its
	// start.
	const [first] = placesRead(body);
	if (first && first.begins < 0) body.scrollTop += first.begins;
}

/** What a press on `button` is about, which its look does not say: the request
 * or the finished work of its card, and the chat, the open session or the list
 * it stands in. */
function aboutOf(button: Element) {
	const card = button.closest<HTMLElement>("[data-request], [data-finished]");
	return {
		card: card?.dataset.request ?? card?.dataset.finished,
		within:
			button.closest(".chat") ??
			button.closest<HTMLElement>("[data-opened]")?.dataset.opened ??
			button.closest(".home") !== null,
	};
}

/** Finds the button that stands for `was` after a render: itself where the
 * render kept it, as it keeps a chat, or else the one that looks the same and is
 * about the same. None when there is none, or more than one, such as the same
 * answer to two questions: the next key press must not act on something else. */
function sameButton(was: HTMLElement): (root: ParentNode) => HTMLElement | undefined {
	const { sessionId } = was.dataset;
	const about = aboutOf(was);
	return (root) => {
		if (was.isConnected) return was;
		const alike = [...root.querySelectorAll("button")].filter((button) => {
			const { card, within } = aboutOf(button);
			if (card !== about.card || within !== about.within) return false;
			// A row keeps its identity while its words change.
			if (sessionId) return button.dataset.sessionId === sessionId;
			return (
				button.className === was.className &&
				button.textContent === was.textContent &&
				button.getAttribute("aria-label") === was.getAttribute("aria-label")
			);
		});
		return alike.length === 1 ? alike[0] : undefined;
	};
}

/** A render replaces DOM nodes, so restore the new scroll owner by identity. */
export function preserveHomeScroll(
	root: HTMLElement,
	render: () => void,
): void {
	const previous = root.querySelector(".home__body");
	const top = previous?.scrollTop ?? 0;
	const read = previous ? placesRead(previous) : [];
	const left = root.querySelector(".tabs")?.scrollLeft ?? 0;
	const group = root.querySelector<HTMLElement>(".home")?.dataset.group;
	const menu = root.querySelector(".home-menu");
	const focused =
		document.activeElement instanceof HTMLElement &&
		root.contains(document.activeElement)
			? document.activeElement
			: undefined;
	const refocus =
		focused instanceof HTMLButtonElement ? sameButton(focused) : undefined;
	render();
	const nextMenu = root.querySelector(".home-menu");
	if (nextMenu) {
		const buttons = [...nextMenu.querySelectorAll<HTMLButtonElement>("button")];
		const replacement = buttons.find(
			(button) =>
				button.getAttribute("aria-label") ===
					focused?.getAttribute("aria-label") &&
				button.getAttribute("role") === focused?.getAttribute("role") &&
				button.textContent === focused?.textContent,
		);
		(replacement ?? buttons[0])?.focus({ preventScroll: true });
	} else if (menu)
		root
			.querySelector<HTMLButtonElement>(".home__view-options")
			?.focus({ preventScroll: true });
	else if (
		group &&
		root.querySelector<HTMLElement>(".home")?.dataset.group === group
	)
		refocus?.(root)?.focus({ preventScroll: true });
	const body = root.querySelector(".home__body");
	const tabs = root.querySelector(".tabs");
	if (
		body &&
		root.querySelector<HTMLElement>(".home")?.dataset.group === group
	)
		restoreReading(body, top, read);
	if (tabs) tabs.scrollLeft = left;
}
