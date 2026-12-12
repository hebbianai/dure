/** While a message about a lost session stands in a terminal pane
 * (`data-message` on a `group/terminal`), what it stands for is not seen.
 *
 * A cover can't do that. The pane's surfaces let what is behind them through,
 * so a cover that paints one mixes both texts (#1623), and an opaque one
 * changes the pane's colour the moment its session drops (owner report
 * 2026-09-14). So the message paints nothing, the terminal keeps its surface,
 * and everything with text of its own wears this. */
export const GONE_UNDER_MESSAGE = "group-data-message/terminal:opacity-0";

/** The same for a terminal's host: its text and all it draws over the text,
 * but not a message that the terminal shows itself (`data-recovery-message`). */
export const HOST_GONE_UNDER_MESSAGE =
	"group-data-message/terminal:[&>*:not([data-recovery-message])]:opacity-0";
