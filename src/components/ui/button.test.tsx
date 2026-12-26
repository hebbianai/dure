// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { readFileSync } from "node:fs";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Dialog, DropdownMenu, Popover } from "radix-ui";
import { IconButton } from "@/components/ui/icon-button";
import { focusByKeyboard } from "@/test/keyboardFocus";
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

describe.each([Button, IconButton])("disabled $name", (Control) => {
  afterEach(cleanup);

  it("keeps its name and describes the reason on keyboard focus and hover", async () => {
    const onFocus = vi.fn();
    const onBlur = vi.fn();
    const onPointerEnter = vi.fn();
    const onPointerLeave = vi.fn();
    render(
      <Control
        disabled
        title="Offline"
        aria-label="Send"
        aria-describedby="hint"
        onFocus={onFocus}
        onBlur={onBlur}
        onPointerEnter={onPointerEnter}
        onPointerLeave={onPointerLeave}
      />,
    );
    const button = screen.getByRole("button", { name: "Send" });
    expect(button.getAttribute("aria-disabled")).toBe("true");
    expect(button).toHaveProperty("disabled", false);
    expect(button.title).toBe("");
    focusByKeyboard(button);
    expect(document.activeElement).toBe(button);
    expect(onFocus).toHaveBeenCalledOnce();
    const tooltip = screen.getByRole("tooltip");
    expect(tooltip.textContent).toBe("Offline");
    expect(button.getAttribute("aria-describedby")?.split(" ")).toEqual(
      expect.arrayContaining(["hint", tooltip.id]),
    );
    act(() => button.blur());
    expect(onBlur).toHaveBeenCalledOnce();
    expect(screen.queryByRole("tooltip")).toBeNull();
    fireEvent.pointerEnter(button);
    fireEvent.pointerMove(button, { pointerType: "mouse" });
    expect((await screen.findByRole("tooltip")).textContent).toBe("Offline");
    fireEvent.pointerLeave(button);
    expect(onPointerEnter).toHaveBeenCalledOnce();
    expect(onPointerLeave).toHaveBeenCalledOnce();
  });

  it.each([
    ["menu", DropdownMenu],
    ["dialog", Popover],
  ] as const)("lets a press outside dismiss a non-modal %s", async (role, { Root, Trigger, Content }) => {
    const onPointerDown = vi.fn();
    render(
      <div onPointerDown={onPointerDown}>
        <Root defaultOpen modal={false}>
          <Trigger>Open</Trigger>
          <Content>Settings</Content>
        </Root>
        <Control disabled title="Offline" aria-label="Send" />
      </div>,
    );
    expect(screen.getByRole(role).textContent).toBe("Settings");
    // Radix installs its document listener on the next turn.
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    const button = screen.getByRole("button", { name: "Send" });
    fireEvent.pointerDown(button, { button: 0, pointerType: "mouse" });
    expect(onPointerDown).toHaveBeenCalledOnce();
    expect(document.activeElement).toBe(button);
    expect(screen.queryByRole(role)).toBeNull();
  });

  it("lets ArrowDown reach the parent outside a popup trigger", () => {
    const onKeyDown = vi.fn();
    render(
      <div onKeyDown={onKeyDown}>
        <Control disabled title="Offline" />
      </div>,
    );
    expect(fireEvent.keyDown(screen.getByRole("button"), { key: "ArrowDown" })).toBe(true);
    expect(onKeyDown).toHaveBeenCalledOnce();
  });

  it("cancels click and keyboard activation, including the form's default submitter", () => {
    const onClick = vi.fn();
    const onSubmit = vi.fn((event) => event.preventDefault());
    render(
      <form onSubmit={onSubmit}>
        <input />
        <Control disabled type="submit" title="Offline" onClick={onClick} />
      </form>,
    );
    const button = screen.getByRole("button");
    for (const key of ["Enter", " "]) {
      expect(fireEvent.keyDown(button, { key })).toBe(false);
      fireEvent.keyUp(button, { key });
    }
    expect(fireEvent.keyDown(button, { key: "Tab" })).toBe(true);
    fireEvent.click(button);
    // Enter in a single text field clicks the default submitter. Removing
    // its submit type would let the browser submit the form directly.
    expect(button).toHaveProperty("type", "submit");
    screen.getByRole("textbox").focus();
    button.click();
    expect(onClick).not.toHaveBeenCalled();
    expect(onSubmit).not.toHaveBeenCalled();
  });
});

describe("disabled Button", () => {
  afterEach(cleanup);

  it("keeps the open trigger tint without hover or active feedback", () => {
    render(<Button variant="outline" aria-expanded disabled title="Offline" />);
    const classes = screen.getByRole("button").className.split(" ");
    expect(classes).toContain("aria-expanded:bg-muted");
    expect(classes).toContain("aria-expanded:text-foreground");
    expect(classes).not.toContain("hover:bg-muted");
    expect(classes).not.toContain("dark:hover:bg-input/50");
    expect(classes).not.toContain("active:not-aria-[haspopup]:translate-y-px");
  });

  it("stays natively disabled without a title", () => {
    render(<Button disabled>Send</Button>);
    const button = screen.getByRole("button");
    expect(button).toHaveProperty("disabled", true);
    focusByKeyboard(button);
    expect(document.activeElement).not.toBe(button);
  });

  it("blocks the slotted child's own activation", () => {
    const onClick = vi.fn();
    render(
      <Button asChild disabled title="Offline">
        <a href="/inbox" onClick={onClick}>Send</a>
      </Button>,
    );
    const link = screen.getByRole("link", { name: "Send" });
    focusByKeyboard(link);
    expect(screen.getByRole("tooltip").textContent).toBe("Offline");
    expect(fireEvent.click(link)).toBe(false);
    expect(onClick).not.toHaveBeenCalled();
    expect(screen.queryByRole("tooltip")).toBeNull();
  });

  it.each([Dialog, Popover])("does not open a click trigger", ({ Root, Trigger }) => {
    const onOpenChange = vi.fn();
    render(
      <Root onOpenChange={onOpenChange}>
        <Trigger asChild>
          <Button disabled title="Offline">Send</Button>
        </Trigger>
      </Root>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    expect(onOpenChange).not.toHaveBeenCalled();
  });
});
