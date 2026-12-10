// A Korean particle after an inserted value has two forms, chosen by the
// value's last sound (을/를, 이/가, 은/는, 과/와, 으로/로), and the copy can't
// know that sound. Writing both forms in brackets ("{name}을(를)") reads as
// machine text (#1575). Korean copy attaches the particle to a fixed noun
// instead ("‘{name}’ 워크스페이스를") or is rephrased so no particle follows
// the value ("{app}에서", "…했습니다: {name}"). The desktop and phone catalog
// tests both hold their Korean copy to this.

/** The bracketed half of a two-form particle: `(를)`, `(가)`, `(으)`, `(와)`…
 *  A bracketed word such as `(선택)` or `(미국)` is not one. */
const BRACKETED_PARTICLE = /\((?:을|를|이|가|은|는|과|와|으|아|야)\)/;

export function hasBracketedParticle(text: string): boolean {
	return BRACKETED_PARTICLE.test(text);
}

/** What a failing check tells the author to do instead. */
export const BRACKETED_PARTICLE_FIX =
	"Attach the particle to a fixed noun after the value, or rephrase so no particle follows it (#1575)";
