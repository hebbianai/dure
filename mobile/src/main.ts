import "./styles.css";
import { startApp } from "./app";
import { startWhenPicturesKept } from "./appStart";
import { forgetKeptPictures, indexedDbValues } from "./keptPictures";

/** The WebView's localStorage, or none where reading it throws. */
function storage(): Storage | undefined {
  try {
    return typeof localStorage === "undefined" ? undefined : localStorage;
  } catch {
    return undefined;
  }
}

const root = document.querySelector<HTMLElement>("#root");
if (!root) throw new Error("#root is missing from index.html");
startWhenPicturesKept({
  start: () => startApp(root),
  storage: storage(),
  values: indexedDbValues(),
  forget: forgetKeptPictures,
});
