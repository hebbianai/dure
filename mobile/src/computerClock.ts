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

/** A running turn may only be dated by its computer. The clock belongs to
 * that computer's live listing. Its methods carry no serializable state. */
export function turnClock(sample: number | undefined, phone = Date.now) {
  const listeners = new Set<() => void>();
  let reading: Clock | undefined;
  let held: number | undefined;
  const notify = () => { for (const tick of listeners) tick(); };
  function answer(ms: number | undefined) {
    // An answer that was longer on its way reads a little early. The running
    // clock already knows better, and a minute never goes back for it.
    const early = reading && held === undefined && ms !== undefined ? reading() - ms : 0;
    if (early > 0 && early < 10_000) return;
    reading = ms !== undefined && Number.isSafeInteger(ms) && ms > 0 && ms <= 8_640_000_000_000_000
      ? computerClock(phone, ms)
      : undefined;
    held = undefined;
    notify();
  }
  answer(sample);
  return {
    now: () => held ?? reading?.(),
    running: () => reading !== undefined && held === undefined,
    // Opening a terminal pauses the list, but its live attachment still dates turns on this computer.
    attachedNow: () => reading?.(),
    answer,
    pause() {
      if (!reading || held !== undefined) return;
      held = reading();
      notify();
    },
    follow(tick: () => void) {
      listeners.add(tick);
      return () => listeners.delete(tick);
    },
  };
}

export type TurnClock = ReturnType<typeof turnClock>;
