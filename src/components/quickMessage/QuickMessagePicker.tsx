import { Check, Plus } from "lucide-react";
import { type KeyboardEvent, type MouseEvent, useEffect, useId, useMemo, useRef, useState } from "react";
import { AgentActivityGlyph } from "@/components/agents/AgentActivityGlyph";
import { composerPaletteOptionId } from "@/components/agents/chat/ChatComposerPalette";
import { SearchField } from "@/components/ui/search-field";
import { t } from "@/lib/i18n";
import type { QuickRecipient } from "@/lib/quickMessage/quickMessageProtocol";
import { matchesSpacesQuery, normalizeSpacesQuery } from "@/lib/spaces/spacesSearch";
import { composingKey } from "@/lib/ui/imeComposition";
import { FLOATING_DARK_EDGE_CLASS, OPAQUE_SURFACE_CLASS } from "@/lib/ui/menuSurface";
import { cn } from "@/lib/utils";
import { rowMarkState } from "@/lib/work/conversationList";

type Item = { is: "recipient"; recipient: QuickRecipient } | { is: "new" };

/** Who the quick message box writes to (#3098): Work's rows in Work's order,
 * found by name, and last a way to start a new agent. A row whose own box
 * only Work shows is greyed and says so; picking it opens Work on it. The
 * list sits under the box, in the window, and the search field keeps the
 * keyboard: arrows move, Enter picks, Esc closes the list. A list the
 * person did not open (`unasked`) marks no row until they move in it, with
 * an arrow key or the pointer: what they type there was on its way to the
 * field, so it finds rows and marks none, and Enter picks nobody. */
export function QuickMessagePicker({
	recipients,
	chosen,
	onPick,
	onNewAgent,
	onClose,
	unasked = false,
	focusKey,
}: {
	recipients: readonly QuickRecipient[];
	chosen: string | null;
	onPick(recipient: QuickRecipient): void;
	onNewAgent(): void;
	onClose(): void;
	/** It opened by itself, the one written to gone: the keys it takes were
	 * meant for the field. Read when it opens, and over once the box is shown
	 * again, which the person asked for. */
	unasked?: boolean;
	/** Counts the times the box was shown: each takes the focus again. */
	focusKey?: number;
}) {
	const id = useId();
	const field = useRef<HTMLInputElement>(null);
	const [query, setQuery] = useState("");
	const found = useMemo(() => {
		const normalized = normalizeSpacesQuery(query);
		return recipients.filter((each) => matchesSpacesQuery(normalized, [each.name, each.detail]));
	}, [recipients, query]);
	const items = useMemo<Item[]>(
		() => [...found.map((recipient): Item => ({ is: "recipient", recipient })), { is: "new" }],
		[found],
	);
	const [active, setActive] = useState(0);
	// The showing in which the list opened by itself, until the person moves
	// in it: no row is marked there (-1), whatever is typed.
	const [unaskedIn, setUnaskedIn] = useState(unasked ? { showing: focusKey } : undefined);
	const unmarked = unaskedIn !== undefined && unaskedIn.showing === focusKey;
	const at = unmarked ? -1 : Math.min(active, items.length - 1);
	const move = (to: number) => {
		setUnaskedIn(undefined);
		setActive(to);
	};
	// Where the pointer was last seen over the list in this showing. A list
	// that appears, or whose rows shift, under a pointer at rest is told of a
	// move the person did not make: only one to another place marks a row.
	const pointer = useRef<{ showing: number | undefined; x: number; y: number }>(undefined);
	const pointerMoved = (event: MouseEvent) => {
		const was = pointer.current;
		pointer.current = { showing: focusKey, x: event.screenX, y: event.screenY };
		return was !== undefined && was.showing === focusKey && (was.x !== event.screenX || was.y !== event.screenY);
	};
	// The row the arrows reach is shown, in the list and in a window too
	// short for it.
	const activeRow = useRef<HTMLDivElement>(null);
	useEffect(() => {
		activeRow.current?.scrollIntoView?.({ block: "nearest" });
	}, [at]);
	// The box shown again takes the focus back.
	useEffect(() => {
		if (focusKey !== undefined) field.current?.focus();
	}, [focusKey]);
	const pick = (item: Item | undefined) => {
		if (!item) return;
		if (item.is === "new") onNewAgent();
		else onPick(item.recipient);
	};
	const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
		// Enter or Escape that ends an input method's composition is its own.
		if (composingKey(event.nativeEvent)) return;
		if (event.key === "ArrowDown" || event.key === "ArrowUp") {
			event.preventDefault();
			const step = event.key === "ArrowDown" ? 1 : -1;
			// From no row, down reaches the first and up the last.
			move(at < 0 && step < 0 ? items.length - 1 : (at + step + items.length) % items.length);
		} else if (event.key === "Enter") {
			event.preventDefault();
			pick(items[at]);
		} else if (event.key === "Escape") {
			// The list closes first; the box stays.
			event.preventDefault();
			event.stopPropagation();
			onClose();
		}
	};
	return (
		<div
			data-slot="quick-message-picker"
			className={cn(
				"flex flex-col gap-1 rounded-xl border border-glass-hairline p-1 shadow-menu",
				FLOATING_DARK_EDGE_CLASS,
				OPAQUE_SURFACE_CLASS,
			)}
		>
			<SearchField
				ref={field}
				value={query}
				placeholder={t("app.quickMessage.findAgent")}
				aria-label={t("app.quickMessage.findAgent")}
				role="combobox"
				aria-expanded
				aria-controls={id}
				aria-activedescendant={at < 0 ? undefined : composerPaletteOptionId(id, at)}
				onChange={(event) => {
					setQuery(event.target.value);
					setActive(0);
				}}
				onKeyDown={onKeyDown}
				inputClassName="h-7"
			/>
			<div id={id} role="listbox" aria-label={t("work.new.to")} className="max-h-72 overflow-y-auto text-xs">
				{found.length === 0 && recipients.length > 0 && (
					<p className="m-0 px-2 py-1.5 text-muted-foreground">{t("app.quickMessage.noMatch")}</p>
				)}
				{items.map((item, index) => {
					const shown = index === at;
					const greyed = item.is === "recipient" && item.recipient.kind === "opensInDure";
					return (
						<div
							key={item.is === "new" ? "new" : item.recipient.id}
							ref={shown ? activeRow : undefined}
							id={composerPaletteOptionId(id, index)}
							role="option"
							aria-selected={shown}
							aria-disabled={greyed || undefined}
							className={cn(
								"my-0.5 flex min-w-0 cursor-default items-center gap-2 rounded-md px-2 py-1",
								shown && "bg-glass-menu-hover",
							)}
							// The search field keeps the focus.
							onMouseDown={(event) => event.preventDefault()}
							onMouseMove={(event) => {
								if (pointerMoved(event) && !shown) move(index);
							}}
							onClick={() => pick(item)}
						>
							{item.is === "new" ? (
								<>
									<Plus aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
									<span className="min-w-0 truncate">{t("app.quickMessage.newAgent")}</span>
								</>
							) : (
								<RecipientRow recipient={item.recipient} chosen={item.recipient.id === chosen} />
							)}
						</div>
					);
				})}
			</div>
		</div>
	);
}

function RecipientRow({ recipient, chosen }: { recipient: QuickRecipient; chosen: boolean }) {
	const { name, detail, provider, waits, kind } = recipient;
	const greyed = kind === "opensInDure";
	return (
		<>
			<AgentActivityGlyph
				agent
				size={14}
				provider={provider}
				activity={rowMarkState(waits, undefined)}
				className={cn("h-4 items-center", greyed && "opacity-60")}
			/>
			<span className={cn("flex min-w-0 flex-1 flex-col", greyed && "text-muted-foreground")}>
				<span className="truncate">{detail ? t("app.menuBar.rowDetail", { name, detail }) : name}</span>
				{greyed && <span className="text-meta">{t("app.quickMessage.opensInDure")}</span>}
			</span>
			{chosen && <Check aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />}
		</>
	);
}
