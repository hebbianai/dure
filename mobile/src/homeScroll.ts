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
			"[data-request], .finished, .home__list",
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
	render();
	const nextMenu = root.querySelector(".home-menu");
	if (nextMenu) {
		const buttons = [...nextMenu.querySelectorAll<HTMLButtonElement>("button")];
		const replacement = buttons.find(
			(button) =>
				button.getAttribute("aria-label") ===
					focused?.getAttribute("aria-label") &&
				button.textContent === focused?.textContent,
		);
		(replacement ?? buttons[0])?.focus({ preventScroll: true });
	} else if (menu)
		root
			.querySelector<HTMLButtonElement>(".home__view-options")
			?.focus({ preventScroll: true });
	else if (
		focused &&
		group &&
		root.querySelector<HTMLElement>(".home")?.dataset.group === group
	) {
		// Census insertion must preserve focus by session identity, not row index.
		const sessionId = focused.dataset.sessionId;
		const replacement = [
			...root.querySelectorAll<HTMLButtonElement>("button"),
		].find((button) =>
			sessionId
				? button.dataset.sessionId === sessionId
				: button.className === focused.className &&
					button.textContent === focused.textContent &&
					button.getAttribute("aria-label") ===
						focused.getAttribute("aria-label"),
		);
		replacement?.focus({ preventScroll: true });
	}
	const body = root.querySelector(".home__body");
	const tabs = root.querySelector(".tabs");
	if (
		body &&
		root.querySelector<HTMLElement>(".home")?.dataset.group === group
	)
		restoreReading(body, top, read);
	if (tabs) tabs.scrollLeft = left;
}
