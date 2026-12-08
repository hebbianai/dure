import { type ReactNode, useEffect, useRef } from "react";
import { MENU_SURFACE_CLASS } from "@/lib/ui/menuSurface";
import { cn } from "@/lib/utils";

export function composerPaletteOptionId(listId: string, index: number) {
	return `${listId}-option-${index}`;
}

/** A list of picks above a chat composer: the `/` commands of an agent
 * chat, the `@` mentions of a team conversation. The textarea keeps focus
 * and owns the keyboard (combobox pattern, `useComposerPalette`); this list
 * only renders and takes pointer picks. */
export function ChatComposerPalette<T>({
	id,
	label,
	items,
	itemKey,
	activeIndex,
	onActiveIndexChange,
	onChoose,
	renderItem,
}: {
	id: string;
	label: string;
	items: readonly T[];
	itemKey(item: T): string;
	activeIndex: number;
	onActiveIndexChange(index: number): void;
	onChoose(item: T): void;
	renderItem(item: T): ReactNode;
}) {
	const activeRef = useRef<HTMLDivElement | null>(null);
	useEffect(() => {
		activeRef.current?.scrollIntoView?.({ block: "nearest" });
	}, [activeIndex]);
	return (
		<div
			id={id}
			role="listbox"
			aria-label={label}
			className={cn(MENU_SURFACE_CLASS, "max-h-64 overflow-y-auto text-xs")}
		>
			{items.map((item, index) => {
				const active = index === activeIndex;
				return (
					<div
						key={itemKey(item)}
						ref={active ? activeRef : undefined}
						id={composerPaletteOptionId(id, index)}
						role="option"
						aria-selected={active}
						className={cn(
							"my-0.5 flex min-w-0 cursor-default items-baseline gap-2 rounded-sm px-2 py-1",
							active && "bg-glass-menu-hover",
						)}
						// Keep focus in the textarea; a pick must not blur the draft.
						onMouseDown={(event) => event.preventDefault()}
						onMouseMove={() => {
							if (!active) onActiveIndexChange(index);
						}}
						onClick={() => onChoose(item)}
					>
						{renderItem(item)}
					</div>
				);
			})}
		</div>
	);
}
