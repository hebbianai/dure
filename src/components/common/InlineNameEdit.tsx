import { type KeyboardEvent, useRef, useState } from "react";
import { Titled } from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";

/** The name and its field sit 4px out from the text on either side, so the
 * hover tint and the field's underline have room while the text keeps its
 * place. Neither reaches past the room its line gives it. */
const NAME_INSET = "-mx-1 max-w-[calc(100%+0.5rem)] px-1";

/** A name that edits where it is shown. It reads as text; a click turns it
 * into a field holding it, Enter or leaving the field saves, Esc cancels.
 * Nothing is saved while the field still holds the name it opened with, so
 * opening and closing it never pins a title that was only shown (an
 * automatic one). The name and its field take the text of where they stand,
 * and the field is as wide as what it holds, so the line keeps its place and
 * its weight while the name is edited. The caller holds `editing`, so a menu
 * can start an edit too (useEditFromMenu). */
export function InlineNameEdit({
	name,
	tooltip,
	label,
	editing,
	onEditingChange,
	onSave,
}: {
	name: string;
	/** What a click on the name does, in a word. */
	tooltip: string;
	/** The field's accessible name. */
	label: string;
	editing: boolean;
	onEditingChange: (editing: boolean) => void;
	/** The field's text as typed, only when it differs from the name the
	 * field opened with. */
	onSave: (value: string) => void;
}) {
	// An edit ended from the keyboard hands focus back to the name; one ended
	// by leaving the field leaves focus where it went.
	const refocusName = useRef(false);

	if (editing) {
		return (
			<InlineNameField
				name={name}
				label={label}
				onEnd={(value, fromKey) => {
					refocusName.current = fromKey;
					if (value !== undefined) onSave(value);
					onEditingChange(false);
				}}
			/>
		);
	}

	return (
		<Titled title={tooltip}>
			<button
				type="button"
				data-slot="inline-name"
				ref={(button) => {
					if (!button || !refocusName.current) return;
					refocusName.current = false;
					button.focus();
				}}
				className={cn(
					NAME_INSET,
					"inline-block cursor-text truncate rounded-sm text-start align-top outline-none hover:bg-glass-tint-hover focus-visible:inset-ring-1 focus-visible:inset-ring-ring",
				)}
				onClick={() => onEditingChange(true)}
			>
				{name}
			</button>
		</Titled>
	);
}

/** One edit's field. It mounts with the edit, so what it opened with and
 * whether it has ended belong to this edit alone. It is as wide as its text,
 * at least 12ch: an unseen copy of the text sizes the cell the field fills. */
function InlineNameField({
	name,
	label,
	onEnd,
}: {
	name: string;
	label: string;
	/** The text to save (undefined: nothing to save) and whether a key ended
	 * the edit. Called once. */
	onEnd: (value: string | undefined, fromKey: boolean) => void;
}) {
	const [openedWith] = useState(name);
	const [draft, setDraft] = useState(name);
	// Enter and Esc end the edit before the field unmounts, and an unmounting
	// field can still report a blur: the first end wins.
	const ended = useRef(false);
	const end = (save: boolean, fromKey: boolean) => {
		if (ended.current) return;
		ended.current = true;
		const changed = draft.trim() !== openedWith.trim();
		onEnd(save && changed ? draft : undefined, fromKey);
	};
	const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
		// Enter also confirms an IME composition; that one is not a save.
		if (event.nativeEvent.isComposing) return;
		if (event.key !== "Enter" && event.key !== "Escape") return;
		event.preventDefault();
		end(event.key === "Enter", true);
	};
	return (
		<span
			data-slot="inline-name-edit"
			className={cn(NAME_INSET, "inline-grid min-w-[12ch] align-top")}
		>
			<span
				aria-hidden="true"
				className="invisible col-start-1 row-start-1 overflow-hidden whitespace-pre"
			>
				{draft}
			</span>
			<input
				// The field replaces the name the person just chose to edit.
				autoFocus
				data-slot="inline-name-field"
				aria-label={label}
				// The cell sizes the field, not the field's own default width.
				size={1}
				value={draft}
				className="col-start-1 row-start-1 w-full min-w-0 bg-transparent p-0 shadow-[inset_0_-1px_0_var(--color-ring)] outline-none select-text"
				onChange={(event) => setDraft(event.target.value)}
				onFocus={(event) => event.currentTarget.select()}
				onBlur={() => end(true, false)}
				onKeyDown={onKeyDown}
			/>
		</span>
	);
}

/** Props for a menu item that starts an in-place edit (InlineNameEdit) and
 * for its menu's content. The edit starts once the menu has closed and given
 * up its focus return: started any earlier, the closing menu hands focus back
 * to its trigger, which blurs the new field and saves the untouched name. */
export function useEditFromMenu(startEdit: () => void) {
	const requested = useRef(false);
	return {
		item: {
			onSelect: () => {
				requested.current = true;
			},
		},
		content: {
			onCloseAutoFocus: (event: Event) => {
				if (!requested.current) return;
				requested.current = false;
				event.preventDefault();
				startEdit();
			},
		},
	};
}
