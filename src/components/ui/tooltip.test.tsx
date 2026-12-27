// @vitest-environment jsdom
import type * as React from "react";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  focusByKeyboard,
  focusWithoutKeyboard,
  pressKey,
} from "@/test/keyboardFocus";
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from "./tooltip";

// jsdom cannot drive Radix's hover open path reliably (pointer transit +
// delay timers), so these tests assert the controlled-open state instead —
// the same rendered output the hover path produces.
function renderOpenTooltip(
  contentProps: Partial<React.ComponentProps<typeof TooltipContent>> = {},
) {
  return render(
    <TooltipProvider>
      <Tooltip open>
        <TooltipTrigger>설정 열기</TooltipTrigger>
        <TooltipContent {...contentProps}>설정 열기 툴팁</TooltipContent>
      </Tooltip>
    </TooltipProvider>,
  );
}

// Portalled content lands in document.body, outside RTL's container. Vitest
// runs without `globals`, so RTL auto-cleanup never registers — clean up
// explicitly or a previous test's portal satisfies the next query.
afterEach(() => {
  cleanup();
  pressKey();
});

const queryContent = () =>
  document.querySelector("[data-slot='tooltip-content']");

describe("Tooltip", () => {
  it("does not reopen for restored focus after the navigation key was released", () => {
    render(
      <Tooltip>
        <TooltipTrigger>Settings</TooltipTrigger>
        <TooltipContent>Open settings</TooltipContent>
      </Tooltip>,
    );
    const trigger = document.querySelector(
      "[data-slot='tooltip-trigger']",
    ) as HTMLElement;
    focusByKeyboard(trigger);
    expect(queryContent()).not.toBeNull();
    fireEvent.keyUp(trigger, { key: "Tab" });
    act(() => trigger.blur());
    act(() => trigger.focus());
    expect(queryContent()).toBeNull();
  });

  it("does not open an ancestor tooltip when a descendant receives focus", () => {
    render(
      <Tooltip>
        <TooltipTrigger asChild>
          <div>
            <button type="button">Child</button>
          </div>
        </TooltipTrigger>
        <TooltipContent>Parent hint</TooltipContent>
      </Tooltip>,
    );
    focusByKeyboard(document.querySelector("button") as HTMLElement);
    expect(queryContent()).toBeNull();
  });

  it("closes a focused tooltip when its window loses focus", () => {
    render(
      <Tooltip>
        <TooltipTrigger>Settings</TooltipTrigger>
        <TooltipContent>Open settings</TooltipContent>
      </Tooltip>,
    );
    focusByKeyboard(
      document.querySelector("[data-slot='tooltip-trigger']") as HTMLElement,
    );
    expect(queryContent()).not.toBeNull();
    fireEvent(window, new Event("blur"));
    expect(queryContent()).toBeNull();
  });

  it.each(["drag", "blur", "pointerdown", "dragstart"])(
    "rejects pending hover after %s",
    async (action) => {
      vi.useFakeTimers();
      try {
        render(
          <Tooltip>
            <TooltipTrigger>Settings</TooltipTrigger>
            <TooltipContent>Open settings</TooltipContent>
          </Tooltip>,
        );
        const trigger = document.querySelector(
          "[data-slot='tooltip-trigger']",
        ) as HTMLElement;
        const move = new Event("pointermove", {
          bubbles: true,
          cancelable: true,
        });
        Object.assign(move, {
          pointerType: "mouse",
          buttons: action === "drag" ? 1 : 0,
        });
        fireEvent(trigger, move);
        if (action === "blur") fireEvent(window, new Event("blur"));
        if (action === "pointerdown") fireEvent.pointerDown(document.body);
        if (action === "dragstart") fireEvent.dragStart(document.body);
        await act(() => vi.advanceTimersByTimeAsync(150));
        expect(queryContent()).toBeNull();
      } finally {
        vi.clearAllTimers();
        vi.useRealTimers();
      }
    },
  );

  it("opens every shared tooltip within 100ms of intentional hover", async () => {
    vi.useFakeTimers();
    try {
      render(
        <Tooltip>
          <TooltipTrigger>Settings</TooltipTrigger>
          <TooltipContent>Open settings</TooltipContent>
        </Tooltip>,
      );
      const trigger = document.querySelector("[data-slot='tooltip-trigger']");
      expect(trigger).not.toBeNull();

      fireEvent.pointerMove(trigger as Element, { pointerType: "mouse" });
      await act(() => vi.advanceTimersByTimeAsync(99));
      expect(queryContent()).toBeNull();

      await act(() => vi.advanceTimersByTimeAsync(1));
      expect(queryContent()?.textContent).toBe("Open settings");
    } finally {
      vi.clearAllTimers();
      vi.useRealTimers();
    }
  });

  it("opens on keyboard focus", () => {
    render(
      <Tooltip>
        <TooltipTrigger>Settings</TooltipTrigger>
        <TooltipContent>Open settings</TooltipContent>
      </Tooltip>,
    );

    focusByKeyboard(
      document.querySelector("[data-slot='tooltip-trigger']") as HTMLElement,
    );
    expect(queryContent()?.textContent).toBe("Open settings");
  });

  it.each(["Enter", "Escape"])(
    "stays closed when %s moved focus here — the user did not walk to it",
    (key) => {
      render(
        <Tooltip>
          <TooltipTrigger>Settings</TooltipTrigger>
          <TooltipContent>Open settings</TooltipContent>
        </Tooltip>,
      );
      const trigger = document.querySelector(
        "[data-slot='tooltip-trigger']",
      ) as HTMLElement;

      pressKey(document, key);
      act(() => trigger.focus());
      expect(queryContent()).toBeNull();
    },
  );

  it("stays closed when focus arrives without the keyboard", () => {
    const onFocus = vi.fn();
    render(
      <Tooltip>
        <TooltipTrigger onFocus={onFocus}>Settings</TooltipTrigger>
        <TooltipContent>Open settings</TooltipContent>
      </Tooltip>,
    );

    focusWithoutKeyboard(
      document.querySelector("[data-slot='tooltip-trigger']") as HTMLElement,
    );
    expect(onFocus).toHaveBeenCalledOnce();
    expect(queryContent()).toBeNull();
  });

  it("닫힘 상태에서는 content를 렌더하지 않는다", () => {
    render(
      <Tooltip>
        <TooltipTrigger>설정 열기</TooltipTrigger>
        <TooltipContent>설정 열기 툴팁</TooltipContent>
      </Tooltip>,
    );
    const trigger = document.querySelector("[data-slot='tooltip-trigger']");
    expect(trigger).not.toBeNull();
    expect(trigger?.textContent).toBe("설정 열기");
    expect(queryContent()).toBeNull();
  });

  it("열림 상태에서 라벨을 담은 content를 렌더한다", () => {
    renderOpenTooltip();
    const content = queryContent();
    expect(content).not.toBeNull();
    expect(content?.textContent).toContain("설정 열기 툴팁");
  });

  it("짧은 설명을 공통 제목·설명 위계로 렌더한다", () => {
    renderOpenTooltip({
      description: "Dure를 닫아도 세션은 계속 실행됩니다.",
    });

    const content = queryContent();
    const label = content?.querySelector("[data-slot='tooltip-label']");
    const description = content?.querySelector(
      "[data-slot='tooltip-description']",
    );
    const arrow = content?.querySelector("[data-slot='tooltip-arrow']");
    expect(label?.textContent).toBe("설정 열기 툴팁");
    expect(description?.textContent).toBe(
      "Dure를 닫아도 세션은 계속 실행됩니다.",
    );
    expect(description?.className).toContain("text-meta");
    expect(description?.className).toContain("text-primary-foreground/70");
    expect(description?.className).toContain("min-w-0");
    expect(description?.className).toContain("break-words");
    expect(description?.className).toContain("leading-3.5");
    expect(label?.className).toContain("font-medium");
    // The two-line form sits on the comp's md geometry (17103:809).
    expect(content?.className).toContain("grid");
    expect(content?.className).toContain("max-w-96");
    expect(content?.className).toContain("gap-0.5");
    expect(content?.className).toContain("rounded-md");
    expect(content?.className).toContain("px-3");
    expect(content?.className).toContain("py-1.5");
    expect(content?.className).toContain("text-left");
    expect(arrow?.getAttribute("width")).toBe("14");
    expect(arrow?.getAttribute("height")).toBe("7");
  });

  it("역전 톤의 유리 면·8px 라운드·12×6·13px·화살표로, 그림자 없이 pane chrome 위에 뜬다", () => {
    renderOpenTooltip();
    const className = queryContent()?.className ?? "";
    const classes = className.split(/\s+/);
    const arrow = queryContent()?.querySelector("[data-slot='tooltip-arrow']");
    // Dockview pane chrome reaches z-index 99. The shared tooltip must clear
    // that ceiling. A fully opaque semantic inverse surface and matching
    // Radix arrow form one crisp speech-bubble silhouette in every theme.
    expect(classes).toContain("z-[110]");
    expect(classes).toContain("rounded-md");
    // Frosted glass in the inverse tone — light on dark, like the system
    // tooltip — with the menus' blur and a hairline instead of a shadow.
    expect(classes).toContain("bg-primary/(--glass-tooltip-alpha)");
    expect(classes).toContain("text-primary-foreground");
    expect(classes).toContain("backdrop-blur-[15px]");
    expect(classes).toContain("border-primary-foreground/10");
    expect(classes).not.toContain("shadow-menu");
    expect(classes).toContain("px-3");
    expect(classes).toContain("py-1.5");
    expect(classes).toContain("text-xs");
    expect(classes).toContain("max-w-96");
    expect(arrow).not.toBeNull();
    expect(arrow?.getAttribute("width")).toBe("14");
    expect(arrow?.getAttribute("height")).toBe("7");
    expect(arrow?.getAttribute("class")).toContain("fill-primary/(--glass-tooltip-alpha)");
    expect(
      queryContent()?.querySelector("[data-slot='tooltip-description']"),
    ).toBeNull();
  });

  it("keeps the lines of a text that has several, aligned to the left", () => {
    render(
      <Tooltip open>
        <TooltipTrigger>Issues</TooltipTrigger>
        <TooltipContent>{"First line\nSecond line"}</TooltipContent>
      </Tooltip>,
    );
    const content = queryContent();
    expect(content?.textContent).toContain("First line\nSecond line");
    expect(content?.className).toContain("whitespace-pre-line");
    expect(content?.className).toContain("text-left");
  });

  it("기본값으로 document.body에 portal된다", () => {
    const { container } = renderOpenTooltip();
    const content = queryContent();
    expect(content).not.toBeNull();
    expect(container.contains(content)).toBe(false);
    expect(document.body.contains(content)).toBe(true);
  });

  it("portalled={false}는 제자리에 렌더한다 — 보조 창(별도 document) 탈출구", () => {
    const { container } = renderOpenTooltip({ portalled: false });
    const content = queryContent();
    expect(content).not.toBeNull();
    expect(container.contains(content)).toBe(true);
  });

  it("container를 주면 그 노드 안으로 portal된다", () => {
    const target = document.createElement("div");
    document.body.appendChild(target);
    try {
      renderOpenTooltip({ container: target });
      const content = queryContent();
      expect(content).not.toBeNull();
      expect(target.contains(content)).toBe(true);
    } finally {
      target.remove();
    }
  });
});
