const NON_TEXT_INPUT_TYPES = new Set([
	"button",
	"checkbox",
	"color",
	"file",
	"image",
	"radio",
	"range",
	"reset",
	"submit",
]);

/** Whether an element itself takes typed text. */
export function takesText(element: Element): boolean {
	const editable = element.getAttribute("contenteditable");
	if (editable !== null && editable !== "false") return true;
	if (element.tagName === "TEXTAREA") return true;
	return (
		element.tagName === "INPUT" &&
		!NON_TEXT_INPUT_TYPES.has((element as HTMLInputElement).type)
	);
}
