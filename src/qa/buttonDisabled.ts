/** A missing button is neither enabled nor disabled while a probe waits for it. */
export function buttonDisabled(button: HTMLButtonElement | null | undefined) {
	return button?.matches(':disabled, [aria-disabled="true"]') ?? null;
}
