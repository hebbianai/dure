/**
 * The computer's clock, read on the phone.
 *
 * A computer dates what it sends (when a piece of work started, ended or
 * last did something) on its own clock, which can be minutes from the
 * phone's. Counted on the phone's clock, such a time reads minutes too long,
 * or not at all. An answer that says what the computer's clock read as it
 * answered lets the phone count on that one clock instead: the computer's
 * reading, plus however long the phone has held the answer. The few
 * milliseconds the answer spent on its way are the only error, and they make
 * a time read short, never past what passed.
 */

/** A clock in Unix milliseconds. */
export type Clock = () => number;

/**
 * The computer's clock, from `computerNowMs`, its reading in an answer the
 * phone takes in now, on `phone`. Without a reading (a computer that predates
 * sending one) the phone's own clock, as times were counted before.
 */
export function computerClock(phone: Clock, computerNowMs: number | undefined): Clock {
  if (computerNowMs === undefined) return phone;
  const offsetMs = computerNowMs - phone();
  return () => phone() + offsetMs;
}
