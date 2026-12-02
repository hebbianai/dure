import { type KeyboardEvent, useRef, useState } from "react";
import { Titled } from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";

/** The name and its field sit 4px out from the text on either side, so the
 * hover tint and the field's edge have room while the text keeps its place. */
const NAME_INSET = "-mx-1 px-1";

/** A name that edits where it is shown. It reads as text; a click turns it
 * into a field holding it, Enter or leaving the field saves, Esc cancels.
 * Nothing is saved while the field still holds the name it opened with, so
 * opening and closing it never pins a title that was only shown (an
 * automatic one). The name and its field take the text of where they stand,
 * so the line keeps its place while the name is edited. The caller holds
 * `editing`, so a menu can start an edit too (useEditFromMenu). */
export function InlineNameEdit({
	name,
	label,
	editing,
	onEditingChange,
	onSave,
}: {
	name: string;
	/** What editing does, in words: the name's tooltip and the field's
	 * accessible name. */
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
		<Titled title={label}>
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
					"inline-block max-w-[calc(100%+0.5rem)] truncate rounded-sm text-start align-top outline-none hover:bg-glass-tint-hover focus-visible:inset-ring-1 focus-visible:inset-ring-ring",
				)}
				onClick={() => onEditingChange(true)}
			>
				{name}
			</button>
		</Titled>
	);
}

/** One edit's field. It mounts with the edit, so what it opened with and
 * whether it has ended belong to this edit alone. */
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
	// Enter and Esc end the edit before the field unmounts, and an unmounting
	// field can still report a blur: the first end wins.
	const ended = useRef(false);
	const end = (field: HTMLInputElement, save: boolean, fromKey: boolean) => {
		if (ended.current) return;
		ended.current = true;
		const changed = field.value.trim() !== openedWith.trim();
		onEnd(save && changed ? field.value : undefined, fromKey);
	};
	const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
		// Enter also confirms an IME composition; that one is not a save.
		if (event.nativeEvent.isComposing) return;
		if (event.key !== "Enter" && event.key !== "Escape") return;
		event.preventDefault();
		end(event.currentTarget, event.key === "Enter", true);
	};
	return (
		<input
			// The field replaces the name the person just chose to edit.
			autoFocus
			data-slot="inline-name-field"
			aria-label={label}
			defaultValue={openedWith}
			className={cn(
				NAME_INSET,
				"w-[calc(100%+0.5rem)] min-w-0 rounded-sm bg-background/70 py-0 inset-ring-1 inset-ring-ring outline-none select-text dark:bg-input/30",
			)}
			onFocus={(event) => event.currentTarget.select()}
			onBlur={(event) => end(event.currentTarget, true, false)}
			onKeyDown={onKeyDown}
		/>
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
