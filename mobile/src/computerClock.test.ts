import { describe, expect, it } from "vitest";
import { computerClock } from "./computerClock";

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
