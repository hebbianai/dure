/** The chat's glass: the composer box and the request card that waits on the
 * person above it or in the transcript wear the same material, so a decision
 * reads as part of the conversation's own controls.
 *
 * glass/chrome is the input-on-glass material (the fill SEARCH_FIELD_SURFACE
 * uses in dark), not the app floor. `bg-background` made a surface darker
 * than the pane it sits on, which reads as sunken: depth here is brightness,
 * not shadow (SOUL §3). In dark it lifts the card one step off the pane and
 * keeps muted copy above 4.5:1; the raised tray (white 15%) is a button's
 * lift and drops that copy under it at card size. The hairline and the card
 * shadow detach it in light.
 *
 * Geometry (radius, padding) and motion stay with each surface. */
export const CHAT_GLASS_SURFACE =
	"border border-glass-hairline bg-glass-chrome shadow-card";
