/** The chat's quiet secondary button, for what to do next under a failure:
 * an outline xs button scaled with the chat's own type, in the muted
 * secondary colour wherever it sits, also inside a notice whose copy wears
 * the error colour. The transcript sizes in em from the reader's chat font,
 * so a fixed-size control would outgrow the words it sits under. In dark it has
 * no fill until hover: the variant's lifts the surface towards the muted label,
 * which then falls under 4.5:1. In light the fill stays, as it is what keeps
 * the label off a see-through pane. */
export const CHAT_QUIET_ACTION =
	"h-auto px-[0.75em] py-[0.3em] text-[1em] leading-[1.3] text-muted-foreground dark:bg-transparent";
