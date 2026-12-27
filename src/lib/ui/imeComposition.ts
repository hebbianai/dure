/** Whether a key belongs to an input method's composition, so it is the
 * input method's and no command: the key that ends a composition comes
 * after compositionend in WebKit, with isComposing false and keyCode 229. */
export function composingKey(event: Pick<KeyboardEvent, "isComposing" | "keyCode">): boolean {
	return event.isComposing || event.keyCode === 229;
}
