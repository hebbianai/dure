// @vitest-environment jsdom

import { readFileSync } from "node:fs";
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ActivityDot } from "@/components/agents/StatusBits";

describe("ActivityDot", () => {
  afterEach(cleanup);

  it("draws working as the green breathing mark with its accessible label", () => {
    render(<ActivityDot activity="working" />);
    const dot = screen.getByRole("img", { name: "작업 중" });

    expect(dot.className).toContain("agent-status-dot");
    expect(dot.dataset.agentTone).toBe("live");
    expect(dot.dataset.agentMotion).toBe("breathe");
    expect(dot.getAttribute("aria-label")).toBe("작업 중");
  });

  it("keeps a finished turn quiet and needs-you in the accent", () => {
    render(<ActivityDot activity="waiting" />);
    const waiting = screen.getByRole("img", { name: "응답 대기" });
    expect(waiting.dataset.agentTone).toBe("rest");
    expect(waiting.dataset.agentMotion).toBe("still");

    cleanup();
    render(<ActivityDot activity="input" />);
    expect(screen.getByRole("img", { name: "입력 대기" }).dataset.agentTone).toBe(
      "attention",
    );
  });

  it("locks a working dot's breath to the document clock and keeps it across re-renders", () => {
    const now = vi.spyOn(performance, "now").mockReturnValue(4_000);
    const { rerender } = render(<ActivityDot activity="working" />);
    const dot = screen.getByRole("img", { name: "작업 중" });
    expect(dot.style.getPropertyValue("--agent-status-breath-delay")).toBe("-1200ms");
    now.mockReturnValue(5_000);
    rerender(<ActivityDot activity="working" unread />);
    expect(dot.style.getPropertyValue("--agent-status-breath-delay")).toBe("-1200ms");
    now.mockRestore();
  });

  it("stills a summary and hides a dot the words beside it already name", () => {
    const { container } = render(<ActivityDot activity="working" still decorative />);
    const dot = container.firstElementChild as HTMLElement;
    expect(dot.dataset.agentTone).toBe("live");
    expect(dot.dataset.agentMotion).toBe("still");
    expect(dot.getAttribute("role")).toBeNull();
    expect(dot.getAttribute("aria-label")).toBeNull();
    expect(dot.getAttribute("aria-hidden")).toBe("true");
    expect(dot.style.getPropertyValue("--agent-status-breath-delay")).toBe("");
  });

  it("reserves the passing pulse for connecting", () => {
    render(<ActivityDot activity="connecting" />);
    const dot = screen.getByRole("img", { name: "연결 중" });
    expect(dot.dataset.agentMotion).toBe("pulse");
    expect(dot.dataset.agentFill).toBe("half");
  });

  it("종료는 속 빈 점으로 남고 unread 링을 받지 않는다", () => {
    render(<ActivityDot activity="exited" unread />);
    const dot = screen.getByRole("img", { name: "종료됨" });

    expect(dot.dataset.agentFill).toBe("hollow");
    expect(dot.className).not.toContain("ring-2");
  });

  it("unread면 유의미 상태에 링을 얹는다", () => {
    render(<ActivityDot activity="input" unread />);

    expect(screen.getByRole("img", { name: "입력 대기" }).className).toContain(
      "ring-2",
    );
  });

  it("strengthens both rings for someone who asked for more contrast", () => {
    render(<ActivityDot activity="working" unread />);
    expect(screen.getByRole("img").className).toContain("contrast-more:ring-foreground");

    const numbers = (file: string, declaration: RegExp) =>
      [...readFileSync(file, "utf8").matchAll(declaration)].map(([, value]) => Number(value));
    const usual = /--agent-status-breath: ([\d.]+);/g;
    const [desktop] = numbers(
      "src/components/agents/agent-status-mark.css",
      /prefers-contrast: more\) \{\s*\.agent-status-dot \{ --agent-status-breath: var\(--agent-status-breath-contrast, ([\d.]+)\)/g,
    );
    // The phone tunes its own.
    const [phone] = numbers("mobile/src/styles.css", /--agent-status-breath-contrast: ([\d.]+);/g);

    expect(desktop).toBeGreaterThan(Math.max(...numbers("src/index.css", usual)));
    expect(phone).toBeGreaterThan(Math.max(...numbers("mobile/src/styles.css", usual)));
  });

  it("상태가 없으면 색·라벨 없는 자리 표시 점만 남는다", () => {
    // Former SpaceRowDot contract: a non-agent row keeps the dot's footprint
    // for row alignment but paints nothing and stays decorative for AT.
    const { container } = render(<ActivityDot activity={undefined} unread />);
    const dot = container.firstElementChild as HTMLElement;

    expect(dot.getAttribute("role")).toBeNull();
    expect(dot.getAttribute("title")).toBeNull();
    expect(dot.getAttribute("aria-label")).toBeNull();
    expect(dot.dataset.agentTone).toBeUndefined();
    expect(dot.className).not.toContain("ring-2");
    expect(dot.className).toContain("agent-status-dot");
  });
});
