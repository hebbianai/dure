/** Quote one value as a literal POSIX shell word. Commands that intentionally
 * accept shell syntax must keep that syntax separate from dynamic values. */
export function shellQuote(value: string): string {
  return `'${value.replace(/'/g, "'\\''")}'`;
}

/** PowerShell -EncodedCommand expects UTF-16LE, including on older Hosts. */
export function utf16LeBase64(value: string): string {
	let bytes = "";
	for (let index = 0; index < value.length; index += 1) {
		const codeUnit = value.charCodeAt(index);
		bytes += String.fromCharCode(codeUnit & 0xff, codeUnit >>> 8);
	}
	return btoa(bytes);
}
