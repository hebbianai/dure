import { describe, expect, it } from "vitest";
import { secretFilter } from "../cli/lib/secret-filter.mjs";

const VALUE = Buffer.from("tok-3141-marker");
const SHOWN = Buffer.from("[NPM_TOKEN]");

/** What a filter lets out of `writes`, written one after another. */
function through(writes, value = VALUE) {
  const filter = secretFilter(value, SHOWN);
  const out = writes.map((write) => filter.write(Buffer.from(write)));
  return Buffer.concat([...out, filter.end()]).toString();
}

describe("dure secret run takes the value out of what the command prints (#2843)", () => {
  it("at every split between two writes", () => {
    const printed = `token is ${VALUE} ok`;
    for (let at = 0; at <= printed.length; at += 1) {
      expect(through([printed.slice(0, at), printed.slice(at)])).toBe("token is [NPM_TOKEN] ok");
    }
  });

  it("twice in a row, at the very end and as the whole output", () => {
    expect(through([`${VALUE}${VALUE}`])).toBe("[NPM_TOKEN][NPM_TOKEN]");
    expect(through(["done: ", `${VALUE}`])).toBe("done: [NPM_TOKEN]");
    expect(through([`${VALUE}`])).toBe("[NPM_TOKEN]");
  });

  it("one byte at a time", () => {
    const printed = `a${VALUE}b${VALUE}`;
    expect(through([...printed])).toBe("a[NPM_TOKEN]b[NPM_TOKEN]");
  });

  it("holds back only an ending that could begin the value", () => {
    const filter = secretFilter(VALUE, SHOWN);
    expect(filter.write(Buffer.from("Password: ")).toString()).toBe("Password: ");
    expect(filter.write(Buffer.from("ready tok-3")).toString()).toBe("ready ");
    expect(filter.write(Buffer.from("x")).toString()).toBe("tok-3x");
    expect(filter.write(Buffer.from("tok-3141-marke")).toString()).toBe("");
    expect(filter.end().toString()).toBe("tok-3141-marke");
  });

  it("finds a value that begins again inside itself", () => {
    const value = Buffer.from("aab");
    expect(through(["aa", "aab"], value)).toBe("aa[NPM_TOKEN]");
    expect(through(["a", "a", "a", "b"], value)).toBe("a[NPM_TOKEN]");
  });

  it("leaves what is not the value alone, bytes included", () => {
    const bytes = [0xff, 0x00, 0xe2, 0x82];
    const filter = secretFilter(VALUE, SHOWN);
    expect(Buffer.concat([filter.write(Buffer.from(bytes)), filter.end()])).toEqual(Buffer.from(bytes));
    expect(through(["tok-3141-markex"])).toBe("tok-3141-markex");
  });

  it("zeroes each chunk once it has read it", () => {
    const chunk = Buffer.from(`say ${VALUE}`);
    expect(secretFilter(VALUE, SHOWN).write(chunk).toString()).toBe("say [NPM_TOKEN]");
    expect(chunk.every((byte) => byte === 0)).toBe(true);
  });
});
