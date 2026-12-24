import { expect, it } from "vitest";

it("compares whole binaries at once", () => {
  const binary = Buffer.alloc(16 * 1024 * 1024, 7);
  expect(Buffer.from(binary)).toEqual(binary);
  expect({ files: [Buffer.from(binary)] }).toStrictEqual({ files: [binary] });
}, 10_000);

it("still tells different bytes, lengths and types apart", () => {
  const binary = Buffer.from("binary");
  expect(Buffer.from("binarz")).not.toEqual(binary);
  expect(Buffer.from("binary+")).not.toEqual(binary);
  expect({ files: [Buffer.from("binarz")] }).not.toEqual({ files: [binary] });
  expect("binary").not.toEqual(binary);
});
