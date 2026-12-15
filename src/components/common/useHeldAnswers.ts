import { type KeyboardEvent, useEffect, useRef, useState } from "react";

/** How long a card takes no answer once it is new or has moved: a press that
 * comes sooner was meant for what stood there before. */
const NEW_CARD_HOLD_MS = 500;

/** No click still belongs to a press that began longer ago. */
const PRESS_MS = 5_000;

/** Whether the card has stood in its place, with the answers it offers now,
 * long enough for a press on it to be its own. */
function useStoodAWhile(
	stack: readonly string[] | undefined,
	offered: unknown,
): boolean {
	const place = JSON.stringify([stack ?? [], offered ?? null]);
	const [stoodIn, setStoodIn] = useState<string>();
	useEffect(() => {
		const timer = setTimeout(() => setStoodIn(place), NEW_CARD_HOLD_MS);
		return () => {
			clearTimeout(timer);
			setStoodIn(undefined);
		};
	}, [place]);
	return stoodIn === place;
}

/** The answers of a card that asks a person something: a press that began
 * while the card was new, or had just moved, answers nothing. `stack` names
 * the cards drawn together with this one, itself included; when it changes,
 * the card may have moved, and the hold starts again. `offered` names the
 * answers the card offers now: an answer that appears moves the others under
 * the pointer, so the hold starts again too. A card meant to hold again for a
 * new question is mounted anew, by its key.
 *
 * Spread `pressHandlers` on the card; `answers(click)` says whether a click
 * on one of its answers is the person's answer. */
export function useHeldAnswers(stack?: readonly string[], offered?: unknown) {
	const held = !useStoodAWhile(stack, offered);
	// The last press on the card, and whether the card was held as it began.
	const press = useRef<{ readonly held: boolean; readonly at: number }>(
		undefined,
	);
	const begin = () => {
		press.current = { held, at: performance.now() };
	};
	const answers = (click?: { readonly detail: number }) => {
		const last =
			press.current && performance.now() - press.current.at < PRESS_MS
				? press.current
				: undefined;
		press.current = undefined;
		// Assistive technology clicks without a pointer or a key.
		const began = last ? !last.held : !(click && click.detail > 0);
		return began && !held;
	};
	const pressHandlers = {
		onPointerDownCapture: begin,
		onPointerCancelCapture: () => {
			press.current = undefined;
		},
		onKeyDownCapture: (event: KeyboardEvent) => {
			if (event.key !== "Enter" && event.key !== " ") return;
			// A typed blank is no press. Enter is one anywhere: it submits.
			if (event.key === " " && !(event.target as Element).closest("button"))
				return;
			if (!event.repeat) begin();
			// A key held down answers once, not every card that follows.
			else if (event.key === "Enter") event.preventDefault();
		},
	};
	/** Whether the press under way began while the card was held. */
	const pressBeganHeld = () => press.current?.held === true;
	return { held, answers, pressHandlers, pressBeganHeld };
}
