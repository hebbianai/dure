import { beforeEach, describe, expect, it } from "vitest";
import { t } from "./i18n";
import { openImageViewer } from "./imageViewer";

const SRC = "data:image/png;base64,iVBORw0KGgo=";

beforeEach(() => {
  document.body.replaceChildren();
});

function viewer(): HTMLElement {
  const found = document.querySelector<HTMLElement>(".image-viewer");
  if (!found) throw new Error("no viewer");
  return found;
}

/** One finger's event, the way the stage receives it. jsdom has no PointerEvent. */
function pointer(target: Element, type: string, id: number, x: number, y: number, at: number) {
  const event = new MouseEvent(type, { bubbles: true, clientX: x, clientY: y });
  Object.defineProperty(event, "pointerId", { value: id });
  Object.defineProperty(event, "timeStamp", { value: at });
  target.dispatchEvent(event);
}

function stageAndPicture() {
  const stage = viewer().querySelector<HTMLElement>(".image-viewer__stage");
  const picture = viewer().querySelector<HTMLImageElement>(".image-viewer__image");
  if (!stage || !picture) throw new Error("no stage");
  return { stage, picture };
}

const scaleOf = (picture: HTMLElement) => Number(/scale\(([\d.]+)\)/.exec(picture.style.transform)?.[1] ?? 1);

describe("the image viewer", () => {
  it("lays the image over everything as a modal dialog, with focus on its close button", () => {
    openImageViewer({ src: SRC, label: "Image #1" });
    expect(viewer().getAttribute("aria-modal")).toBe("true");
    expect(viewer().querySelector("img")?.alt).toBe("Image #1");
    const close = viewer().querySelector<HTMLButtonElement>(".image-viewer__close");
    expect(close?.getAttribute("aria-label")).toBe(t("chat.image.close"));
    expect(document.activeElement).toBe(close);
  });

  it("closes from its button, a tap beside the picture, Escape, or its owner", () => {
    const opener = document.createElement("button");
    document.body.append(opener);
    opener.focus();

    openImageViewer({ src: SRC, label: "a" });
    viewer().querySelector<HTMLButtonElement>(".image-viewer__close")?.click();
    expect(document.querySelector(".image-viewer")).toBeNull();
    expect(document.activeElement).toBe(opener);

    openImageViewer({ src: SRC, label: "b" });
    const stage = viewer().querySelector<HTMLElement>(".image-viewer__stage");
    if (!stage) throw new Error("no stage");
    pointer(stage, "pointerdown", 1, 20, 700, 0);
    pointer(stage, "pointerup", 1, 20, 700, 80);
    expect(document.querySelector(".image-viewer")).toBeNull();

    openImageViewer({ src: SRC, label: "c" });
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    expect(document.querySelector(".image-viewer")).toBeNull();

    const owned = openImageViewer({ src: SRC, label: "d" });
    owned.close();
    owned.close();
    expect(document.querySelector(".image-viewer")).toBeNull();
  });

  it("zooms with two fingers and fits again on a double tap", () => {
    openImageViewer({ src: SRC, label: "Image #1" });
    const { stage, picture } = stageAndPicture();
    pointer(picture, "pointerdown", 1, 100, 400, 0);
    pointer(picture, "pointerdown", 2, 200, 400, 10);
    pointer(picture, "pointermove", 2, 300, 400, 40);
    expect(scaleOf(picture)).toBe(2);
    pointer(picture, "pointerup", 2, 300, 400, 60);
    pointer(picture, "pointerup", 1, 100, 400, 70);

    pointer(picture, "pointerdown", 1, 150, 400, 500);
    pointer(picture, "pointerup", 1, 150, 400, 560);
    pointer(picture, "pointerdown", 1, 150, 400, 650);
    pointer(picture, "pointerup", 1, 150, 400, 700);
    expect(scaleOf(picture)).toBe(1);
    expect(stage.isConnected).toBe(true);
  });

  it("double taps in to zoom, and a tap on the picture never closes it", () => {
    openImageViewer({ src: SRC, label: "Image #1" });
    const { picture } = stageAndPicture();
    pointer(picture, "pointerdown", 1, 150, 400, 0);
    pointer(picture, "pointerup", 1, 150, 400, 60);
    expect(document.querySelector(".image-viewer")).not.toBeNull();
    pointer(picture, "pointerdown", 1, 150, 400, 150);
    pointer(picture, "pointerup", 1, 150, 400, 200);
    expect(scaleOf(picture)).toBe(2.5);
  });

  it("closes on a swipe down of the fitted picture, and springs back from a short one", () => {
    openImageViewer({ src: SRC, label: "Image #1" });
    const { picture } = stageAndPicture();
    pointer(picture, "pointerdown", 1, 150, 300, 0);
    pointer(picture, "pointermove", 1, 150, 340, 300);
    expect(picture.style.transform).toContain("translate(0px, 40px)");
    pointer(picture, "pointerup", 1, 150, 340, 600);
    expect(document.querySelector(".image-viewer")).not.toBeNull();
    expect(picture.style.transform).not.toContain("40px");

    pointer(picture, "pointerdown", 1, 150, 300, 1_000);
    pointer(picture, "pointermove", 1, 150, 460, 1_300);
    pointer(picture, "pointerup", 1, 150, 460, 1_400);
    expect(document.querySelector(".image-viewer")).toBeNull();
  });
});
