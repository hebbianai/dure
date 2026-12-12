/** The Needs you cards in view with their start scrolled out of it, and how far. */
function cutCards(body: Element | null): Map<string | undefined, number> {
	const top = body?.getBoundingClientRect().top ?? 0;
	const cut = new Map<string | undefined, number>();
	for (const card of body?.querySelectorAll<HTMLElement>("[data-request]") ??
		[]) {
		const { top: begins, bottom: ends } = card.getBoundingClientRect();
		if (begins < top && ends > top) cut.set(card.dataset.request, top - begins);
	}
	return cut;
}

/** A render replaces DOM nodes, so restore the new scroll owner by identity. */
export function preserveHomeScroll(
	root: HTMLElement,
	render: () => void,
): void {
	const top = root.querySelector(".home__body")?.scrollTop ?? 0;
	const wereCut = cutCards(root.querySelector(".home__body"));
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
	) {
		body.scrollTop = top;
		// A request that came into the place of another is read from its start.
		for (const [request, by] of cutCards(body))
			if (!wereCut.has(request)) body.scrollTop -= by;
	}
	if (tabs) tabs.scrollLeft = left;
}
