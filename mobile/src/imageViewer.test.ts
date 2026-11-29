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

describe("the image viewer", () => {
  it("lays the image over everything as a modal dialog, with focus on its close button", () => {
    openImageViewer({ src: SRC, label: "Image #1" });
    expect(viewer().getAttribute("aria-modal")).toBe("true");
    expect(viewer().querySelector("img")?.alt).toBe("Image #1");
    const close = viewer().querySelector<HTMLButtonElement>(".image-viewer__close");
    expect(close?.getAttribute("aria-label")).toBe(t("chat.image.close"));
    expect(document.activeElement).toBe(close);
  });

  it("shows the picture at its own size on a tap, and fits it again on the next", () => {
    openImageViewer({ src: SRC, label: "Image #1" });
    const picture = viewer().querySelector("img");
    picture?.click();
    expect(viewer().classList.contains("image-viewer--actual")).toBe(true);
    picture?.click();
    expect(viewer().classList.contains("image-viewer--actual")).toBe(false);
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
    viewer().querySelector<HTMLElement>(".image-viewer__stage")?.click();
    expect(document.querySelector(".image-viewer")).toBeNull();

    openImageViewer({ src: SRC, label: "c" });
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    expect(document.querySelector(".image-viewer")).toBeNull();

    const owned = openImageViewer({ src: SRC, label: "d" });
    owned.close();
    owned.close();
    expect(document.querySelector(".image-viewer")).toBeNull();
  });
});
