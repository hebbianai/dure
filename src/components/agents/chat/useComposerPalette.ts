import { type KeyboardEvent, useId, useState } from "react";
import { composerPaletteOptionId } from "@/components/agents/chat/ChatComposerPalette";

/** The keyboard and open state of a composer palette (`ChatComposerPalette`).
 * It is open while there are picks and the person has not dismissed it for
 * this draft with Esc. Arrows move the pick, Tab or Enter takes it; the
 * caller decides what taking it does. */
export function useComposerPalette<T>({
	items,
	draft,
	onChoose,
}: {
	items: readonly T[];
	draft: string;
	onChoose(item: T, key: "Tab" | "Enter"): void;
}) {
	const id = useId();
	const [dismissedFor, setDismissedFor] = useState<string | null>(null);
	const [activeIndex, setActiveIndex] = useState(0);
	const open = items.length > 0 && dismissedFor !== draft;
	const active = open ? Math.min(activeIndex, items.length - 1) : -1;
	return {
		open,
		/** A new draft starts at the first pick. */
		restart: () => setActiveIndex(0),
		onKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
			if (!open || event.nativeEvent.isComposing) return;
			const item = items[active];
			const count = items.length;
			if (event.key === "ArrowDown" || event.key === "ArrowUp") {
				event.preventDefault();
				const step = event.key === "ArrowDown" ? 1 : -1;
				setActiveIndex((active + step + count) % count);
			} else if (event.key === "Escape") {
				event.preventDefault();
				event.stopPropagation();
				setDismissedFor(draft);
			} else if (
				item !== undefined &&
				!event.shiftKey &&
				(event.key === "Tab" || event.key === "Enter")
			) {
				event.preventDefault();
				onChoose(item, event.key);
			}
		},
		inputAria: open
			? {
					"aria-controls": id,
					"aria-activedescendant": composerPaletteOptionId(id, active),
				}
			: {},
		list: {
			id,
			items,
			activeIndex: active,
			onActiveIndexChange: setActiveIndex,
		},
	};
}
