// A Korean particle after an inserted value has two forms, chosen by the
// value's last sound (을/를, 이/가, 은/는, 과/와, 으로/로), and the copy can't
// know that sound. Writing both forms in brackets ("{name}을(를)") reads as
// machine text (#1575). Korean copy attaches the particle to a fixed noun
// instead ("‘{name}’ 워크스페이스를") or is rephrased so no particle follows
// the value ("{app}에서", "…했습니다: {name}"). The desktop and phone catalog
// tests both hold their Korean copy to this.

/** The bracketed half of a two-form particle, in ASCII or full-width
 *  brackets, attached to the word before it (`을(를)`, `}(으)로`) or to the
 *  word after it (`{name} (으)로`). A bracketed word such as `(선택)` or
 *  `(미국)` is not one, nor is a list marker that stands apart on both sides
 *  (`(가) 첫째 조건`). */
const BRACKETED_PARTICLE =
	/\S[(（](?:을|를|이|가|은|는|과|와|으|아|야)[)）]|[(（](?:을|를|이|가|은|는|과|와|으|아|야)[)）][가-힣]/;

export function hasBracketedParticle(text: string): boolean {
	return BRACKETED_PARTICLE.test(text);
}

/** What a failing check tells the author to do instead. */
export const BRACKETED_PARTICLE_FIX =
	"Attach the particle to a fixed noun after the value, or rephrase so no particle follows it (#1575)";
