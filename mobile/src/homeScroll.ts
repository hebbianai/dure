/** A request's card, or what follows them all, by its distance from the top
 * edge of home's body. */
interface Place {
	/** The request's key; none for what follows the requests. */
	readonly request?: string;
	readonly begins: number;
	readonly inView: boolean;
}

/** Where the Needs you cards stand, from the top, and where they end. The list
 * below them orders itself anew as agents work, so its rows are no places. */
function placesIn(body: Element): Place[] {
	const view = body.getBoundingClientRect();
	const place = (element: Element, request?: string): Place => {
		const { top, bottom } = element.getBoundingClientRect();
		return {
			...(request === undefined ? {} : { request }),
			begins: top - view.top,
			inView: bottom > view.top && top < view.bottom,
		};
	};
	const places = [
		...body.querySelectorAll<HTMLElement>("[data-request]"),
	].map((card) => place(card, card.dataset.request));
	const last =
		body.querySelector(".needs-you") ?? body.querySelector(".home__pull");
	const rest = last?.nextElementSibling;
	return rest ? [...places, place(rest)] : places;
}

/** Puts `body` back to where the person read: what they saw of the requests, or
 * of what follows them, keeps its place as cards above it come and go. */
function restoreReading(
	body: Element,
	scrollTop: number,
	before: readonly Place[],
): void {
	body.scrollTop = scrollTop;
	// At the top one sees what comes in.
	if (scrollTop === 0) return;
	const after = placesIn(body);
	const shown = before.filter(
		({ request, begins, inView }) =>
			inView || (request === undefined && begins <= 0),
	);
	const kept = shown.find(({ request }) =>
		after.some((place) => place.request === request),
	);
	const now = after.find(({ request }) => request === kept?.request);
	if (kept && now) body.scrollTop += now.begins - kept.begins;
	if (kept === shown[0]) return;
	// The request they read is gone. One that came into its place is read from
	// its first line.
	const first = placesIn(body).find(({ inView }) => inView);
	if (
		first?.request !== undefined &&
		first.begins < 0 &&
		!shown.some(({ request }) => request === first.request)
	)
		body.scrollTop += first.begins;
}

/** A render replaces DOM nodes, so restore the new scroll owner by identity. */
export function preserveHomeScroll(
	root: HTMLElement,
	render: () => void,
): void {
	const read = root.querySelector(".home__body");
	const top = read?.scrollTop ?? 0;
	const before = read && top > 0 ? placesIn(read) : [];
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
		restoreReading(body, top, before);
	if (tabs) tabs.scrollLeft = left;
}
