/** This close to its top, home shows what comes in: less than a heading. */
const NEAR_TOP = 40;

/** A request's card, or a list of rows, by its distance from the top edge of
 * home's body. */
interface Place {
	readonly name: string;
	readonly begins: number;
	readonly inView: boolean;
}

/** The places home can keep: the requests, from the top, then the lists they
 * stand in. A list's place is where its rows past its requests begin, so a
 * request that comes in at its top moves nothing below it. The rows order
 * themselves anew as agents work, so they are no places of their own. */
function placesIn(body: Element): Place[] {
	const view = body.getBoundingClientRect();
	const place = (element: HTMLElement, name: string, from: Element = element): Place => {
		const { top, bottom } = element.getBoundingClientRect();
		return {
			name,
			begins: from.getBoundingClientRect().top - view.top,
			inView: bottom > view.top && top < view.bottom,
		};
	};
	return [
		...[...body.querySelectorAll<HTMLElement>("[data-request]")].map((request) =>
			place(request, `request ${request.dataset.request}`),
		),
		...[...body.querySelectorAll<HTMLElement>("[data-list]")].map((list) =>
			place(
				list,
				`list ${list.dataset.list}`,
				[...list.children].find((row) => !(row as HTMLElement).dataset.request),
			),
		),
	];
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
	// A request read is what to keep; a list only when none was.
	const requests = read.filter(({ name }) => name.startsWith("request "));
	const candidates = requests.length ? requests : read;
	const kept = candidates.find(({ name }) => after.has(name));
	if (kept)
		body.scrollTop += (after.get(kept.name)?.begins ?? 0) - kept.begins;
	// The rest of a card that stood above what they read may go.
	const half = body.getBoundingClientRect().height / 2;
	if (kept && (kept === candidates[0] || kept.begins < half)) return;
	// The request they read is gone. What came into its place is read from its
	// start.
	const [first] = placesRead(body);
	if (first && first.begins < 0) body.scrollTop += first.begins;
}

/** Brings the card of `request` into view on home; says whether it is there. */
export function showRequest(root: HTMLElement, request: string): boolean {
	const body = root.querySelector(".home__body");
	const card = [
		...(body?.querySelectorAll<HTMLElement>("[data-request]") ?? []),
	].find(({ dataset }) => dataset.request === request);
	if (!body || !card) return false;
	const view = body.getBoundingClientRect();
	const { top, bottom } = card.getBoundingClientRect();
	if (top < view.top || bottom > view.bottom) body.scrollTop += top - view.top;
	return true;
}

/** The controls and opened file changes that keep focus across a render. */
const REMEMBER = ".needs-you__remember input";
const TAKES_FOCUS = `button, .diff__row[tabindex], ${REMEMBER}`;

/** What a press on `button` is about, which its look does not say: the request
 * of its card, and the chat, the open session or the list it stands in. */
function aboutOf(button: Element) {
	const card = button.closest<HTMLElement>("[data-request]");
	return {
		card: card?.dataset.request,
		within:
			button.closest(".chat") ??
			button.closest<HTMLElement>("[data-opened]")?.dataset.opened ??
			button.closest(".home") !== null,
	};
}

/** Finds the button or line that stands for `was` after a render: itself where the
 * render kept it, as it keeps a chat, or else the one that looks the same and is
 * about the same. None when there is none, or more than one, such as the same
 * answer to two questions: the next key press must not act on something else. */
function sameControl(was: HTMLElement): (root: ParentNode) => HTMLElement | undefined {
	const { sessionId } = was.dataset;
	const about = aboutOf(was);
	return (root) => {
		if (was.isConnected) return was;
		const alike = [...root.querySelectorAll<HTMLElement>(TAKES_FOCUS)].filter((button) => {
			const { card, within } = aboutOf(button);
			if (card !== about.card || within !== about.within) return false;
			// A row keeps its identity while its words change.
			if (sessionId) return button.dataset.sessionId === sessionId;
			return (
				button.className === was.className &&
				button.dataset.diffPath === was.dataset.diffPath &&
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
	const previous = root.querySelector<HTMLElement>(".home__body");
	const top = previous?.scrollTop ?? 0;
	const searching = root.querySelector(".work-search__input") !== null;
	const read = previous && !searching ? placesRead(previous) : [];
	const focused =
		document.activeElement instanceof HTMLElement &&
		root.contains(document.activeElement)
			? document.activeElement
			: undefined;
	const refocus =
		focused?.matches(TAKES_FOCUS) ? sameControl(focused) : undefined;
	// The draft check lives on the card. A refresh can replace that card,
	// but only its exact request on the same computer keeps the check.
	const checks = [...(previous?.querySelectorAll<HTMLInputElement>(`${REMEMBER}:checked`) ?? [])].map(sameControl);
	render();
	// The list as it was, or Search as it was: the same rows to come back to.
	const same =
		previous !== null &&
		(root.querySelector(".work-search__input") !== null) === searching;
	if (same) refocus?.(root)?.focus({ preventScroll: true });
	const body = root.querySelector<HTMLElement>(".home__body");
	if (!body || !same) return;
	for (const find of checks) {
		const check = find(body);
		if (check instanceof HTMLInputElement) check.checked = true;
	}
	// Search has no card anchor, and the drawer keeps its geometry even when hidden.
	if (searching) body.scrollTop = top;
	else restoreReading(body, top, read);
}
