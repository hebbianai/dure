// Where the Work detail's columns stand along its sideways scroll. The
// module imports no store or React.

/** A stretch of the detail's sideways axis, in its scrolled content: where
 * it starts and how wide it is. */
export interface WorkColumnSpan {
	readonly start: number;
	readonly size: number;
}

/** A layout's fraction of a pixel, which rounding can put on either edge. */
const ROUNDING_PX = 1;

/** Whether `column` stands whole in the detail's `view`. */
export function workColumnWhole(
	view: WorkColumnSpan,
	column: WorkColumnSpan,
): boolean {
	return (
		column.start >= view.start - ROUNDING_PX &&
		column.start + column.size <= view.start + view.size + ROUNDING_PX
	);
}

/** Where the view starts once `column` is in it, moved as little as it can
 * be: where it is when the column is whole already, and at the column's
 * start when the column is wider than the view. */
export function workColumnInView(
	view: WorkColumnSpan,
	column: WorkColumnSpan,
): number {
	if (workColumnWhole(view, column)) return view.start;
	if (column.size >= view.size || column.start < view.start) {
		return column.start;
	}
	return column.start + column.size - view.size;
}
