import { cn } from "@/lib/utils";

/** `text` with `name` kept on one line: a browser also breaks after the
 * hyphen of a name such as "build-box". `className` styles `name`, such as a
 * command set in the code face. */
export function KeepWhole({
	text,
	name,
	className,
}: {
	text: string;
	name?: string;
	className?: string;
}) {
	const at = name ? text.indexOf(name) : -1;
	if (!name || at < 0) return text;
	return (
		<>
			{text.slice(0, at)}
			<span className={cn("whitespace-nowrap", className)}>{name}</span>
			{text.slice(at + name.length)}
		</>
	);
}
