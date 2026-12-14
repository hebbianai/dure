// What the run with two real apps looks for on a window, as XPath.

/** An XPath string literal for `text`, whatever quotes it holds. */
export function quoted(text) {
  if (!text.includes("'")) return `'${text}'`;
  if (!text.includes('"')) return `"${text}"`;
  return `concat(${text.split("'").map((part) => `'${part}'`).join(`, "'", `)})`;
}

export const buttonContaining = (text) =>
  `//*[(self::button or @role='menuitem' or @role='button' or @role='tab' or self::a)][contains(normalize-space(.), ${quoted(text)})]`;
// A rail tab's name carries what it counts ("Channels · 2 unread"), so a
// name followed by its count is the same button.
export const button = (text) =>
  `//*[(self::button or @role='menuitem' or @role='button' or @role='tab' or self::a)][normalize-space(.)=${quoted(text)} or @aria-label=${quoted(text)} or starts-with(@aria-label, ${quoted(`${text} · `)})]`;
export const containing = (text) => `//*[contains(normalize-space(.), ${quoted(text)}) and not(.//*[contains(normalize-space(.), ${quoted(text)})])]`;
export const field = (label) =>
  `(//label[normalize-space(.)=${quoted(label)}]/following::*[self::input or self::textarea][1])`;

/** The composer of the channel both write in. */
export const inPlans = `//textarea[@placeholder='Message #plans' or @placeholder='Message plans']`;
