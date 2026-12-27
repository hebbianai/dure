import type { ReactNode } from "react";

/** `text` whose `whole` parts, in their order, each stay on one line that has room. */
export function UncutText({ text, whole = [] }: { text: string; whole?: readonly string[] }) {
	const shown: ReactNode[] = [];
	let from = 0;
	for (const part of whole) {
		const at = part ? text.indexOf(part, from) : -1;
		if (at < 0) continue;
		shown.push(text.slice(from, at), <span key={at} className="inline-block max-w-full">{part}</span>);
		from = at + part.length;
	}
	return <>{shown}{text.slice(from)}</>;
}
