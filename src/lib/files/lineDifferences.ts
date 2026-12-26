/** More line pairs than this are not compared: every line in between counts. */
const MAX_PAIRS = 4_000_000;

/** The 1-based lines of each text that the other one doesn't have in the same
 * order. Line endings don't count. */
export function lineDifferences(one: string, other: string): { one: number[]; other: number[] } {
	const [a, b] = [one, other].map((text) => text.split(/\r?\n/));
	let start = 0;
	while (start < a.length && start < b.length && a[start] === b[start]) start += 1;
	let [aEnd, bEnd] = [a.length, b.length];
	while (aEnd > start && bEnd > start && a[aEnd - 1] === b[bEnd - 1]) {
		aEnd -= 1;
		bEnd -= 1;
	}
	const [rows, columns] = [aEnd - start, bEnd - start];
	const compared = rows * columns <= MAX_PAIRS;
	// kept[row, column]: how many lines the rest of both have in common.
	const width = columns + 1;
	const kept = new Uint32Array(compared ? (rows + 1) * width : 0);
	if (compared)
		for (let row = rows - 1; row >= 0; row -= 1)
			for (let column = columns - 1; column >= 0; column -= 1)
				kept[row * width + column] =
					a[start + row] === b[start + column]
						? kept[(row + 1) * width + column + 1] + 1
						: Math.max(kept[(row + 1) * width + column], kept[row * width + column + 1]);
	const differences = { one: [] as number[], other: [] as number[] };
	let [row, column] = [0, 0];
	while (row < rows || column < columns) {
		const both = row < rows && column < columns;
		if (compared && both && a[start + row] === b[start + column]) {
			row += 1;
			column += 1;
		} else if (
			row < rows &&
			(!both || !compared || kept[(row + 1) * width + column] >= kept[row * width + column + 1])
		) {
			differences.one.push(start + row + 1);
			row += 1;
		} else {
			differences.other.push(start + column + 1);
			column += 1;
		}
	}
	return differences;
}
