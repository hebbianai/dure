import { describe, expect, it } from "vitest";
import { computerClock, turnClock } from "./computerClock";

const COMPUTER_NOW = 1_793_600_000_000;
const MINUTE = 60_000;

describe("computerClock", () => {
  for (const [clock, skew] of [
    ["ahead of", 7 * MINUTE],
    ["behind", -7 * MINUTE],
  ] as const) {
    it(`reads the computer's time with the phone's clock minutes ${clock} it`, () => {
      let phone = COMPUTER_NOW + skew;
      const computer = computerClock(() => phone, COMPUTER_NOW);
      expect(computer()).toBe(COMPUTER_NOW);
      // It goes on with the phone's clock from the computer's reading.
      phone += 90_000;
      expect(computer()).toBe(COMPUTER_NOW + 90_000);
    });
  }

  it("is the phone's own clock for a computer that sends no reading", () => {
    let phone = COMPUTER_NOW + 7 * MINUTE;
    const computer = computerClock(() => phone, undefined);
    expect(computer()).toBe(COMPUTER_NOW + 7 * MINUTE);
    phone += 90_000;
    expect(computer()).toBe(COMPUTER_NOW + 7 * MINUTE + 90_000);
  });
});

describe("turnClock", () => {
  it("keeps the computer's time for an attached session while the hidden list stays still", () => {
    let phone = COMPUTER_NOW + 7 * MINUTE;
    const clock = turnClock(COMPUTER_NOW, () => phone);
    clock.pause();
    phone += MINUTE;
    expect(clock.now()).toBe(COMPUTER_NOW);
    expect(clock.running()).toBe(false);
    expect(clock.attachedNow()).toBe(COMPUTER_NOW + MINUTE);
  });

  it("never goes back for an answer that was longer on its way, and takes a real change", () => {
    let phone = COMPUTER_NOW;
    const clock = turnClock(COMPUTER_NOW, () => phone);
    phone += 2_000;
    clock.answer(COMPUTER_NOW + 500);
    expect(clock.now()).toBe(COMPUTER_NOW + 2_000);
    clock.answer(COMPUTER_NOW + 2_100);
    expect(clock.now()).toBe(COMPUTER_NOW + 2_100);
    // The computer's clock was set back.
    clock.answer(COMPUTER_NOW - 5 * MINUTE);
    expect(clock.now()).toBe(COMPUTER_NOW - 5 * MINUTE);
    // A computer that stops sending its clock dates nothing.
    clock.answer(undefined);
    expect(clock.now()).toBeUndefined();
  });
});
