// @vitest-environment jsdom

import { cleanup, render, screen } from "@testing-library/react";
import { readFileSync } from "node:fs";
import { afterEach, describe, expect, it } from "vitest";
import { Button } from "@/components/ui/button";

describe("Button glass variant", () => {
  afterEach(cleanup);

  it("유리 면을 유지하고 테마별 hover 틴트만 더한다", () => {
    render(<Button variant="glass">Glass</Button>);
    const classes = screen.getByRole("button").className;

    expect(classes).toContain("bg-glass-tray");
    expect(classes).toContain("shadow-tray");
    expect(classes).toContain(
      "hover:[background:linear-gradient(var(--glass-tint-hover),var(--glass-tint-hover)),var(--glass-tray)]",
    );
    expect(classes).not.toContain("color-mix");
  });

  it("라이트 tray는 Figma의 불투명 흰색 변수를 쓴다", () => {
    const css = readFileSync("src/index.css", "utf8");

    expect(css).toMatch(/:root\s*\{[\s\S]*?--glass-tray:\s*#ffffff;/);
  });
});

describe("Button wrap", () => {
  afterEach(cleanup);

  it.each(["xs", "sm", "default", "lg"] as const)(
    "lets a %s label wrap and is at least as high as the size",
    (size) => {
      render(
        <>
          <Button size={size}>Plain</Button>
          <Button size={size} wrap>
            Wrapping
          </Button>
        </>,
      );
      const [plain, wrapping] = screen
        .getAllByRole("button")
        .map((button) => button.className.split(" "));
      const height = plain.find((name) => /^h-\d/.test(name));

      expect(plain).toContain("whitespace-nowrap");
      expect(wrapping).not.toContain("whitespace-nowrap");
      expect(wrapping).toEqual(
        expect.arrayContaining([
          "whitespace-normal",
          "wrap-anywhere",
          "max-w-full",
          "shrink",
        ]),
      );
      expect(wrapping).not.toContain(height);
      expect(wrapping).toContain(`min-${height}`);
    },
  );

  it("gives the label the room of its icon where the place is narrowest", () => {
    render(
      <div className="@container">
        <Button wrap>
          <svg aria-hidden="true" />
          Wrapping
        </Button>
      </div>,
    );
    expect(screen.getByRole("button").className.split(" ")).toContain(
      "@max-[120px]:[&>svg]:hidden",
    );
  });
});
