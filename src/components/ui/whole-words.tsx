import { Fragment } from "react";

/** `text` wrapped only at its spaces. A browser also breaks after a hyphen,
 *  which would split an option from its dash or a computer's name in two, and
 *  inside a Korean word. A word longer than the line still breaks. */
export function WholeWords({ text }: { text: string }) {
	return text.split(" ").map((word, index) => (
		<Fragment key={index}>
			{index > 0 && " "}
			<span className="inline-block max-w-full">{word}</span>
		</Fragment>
	));
}
