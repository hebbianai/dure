import "./styles.css";
import { startApp } from "./app";
import { keepPicturesIn } from "./chatQueue";
import { budgetedPictureStore, indexedDbValues } from "./keptPictures";

/** How long the app waits for the pictures kept from its last run. */
const KEPT_PICTURES_WAIT_MS = 1_500;

const root = document.querySelector<HTMLElement>("#root");
if (!root) throw new Error("#root is missing from index.html");
const values = indexedDbValues();
if (!values || typeof localStorage === "undefined") {
  startApp(root);
} else {
  // Queued pictures from the last run are taken back before any chat opens;
  // a store slower than the wait is left, and its pictures read as gone.
  let started = false;
  const start = () => {
    if (started) return;
    started = true;
    startApp(root);
  };
  setTimeout(start, KEPT_PICTURES_WAIT_MS);
  void keepPicturesIn(localStorage, budgetedPictureStore(values), () => started).then(start);
}
