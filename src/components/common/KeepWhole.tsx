/** `text` with `name` kept on one line: a browser also breaks after the
 * hyphen of a name such as "build-box". */
export function KeepWhole({ text, name }: { text: string; name?: string }) {
	const at = name ? text.indexOf(name) : -1;
	if (!name || at < 0) return text;
	return (
		<>
			{text.slice(0, at)}
			<span className="whitespace-nowrap">{name}</span>
			{text.slice(at + name.length)}
		</>
	);
}
