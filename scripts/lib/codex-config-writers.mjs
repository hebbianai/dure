// What `codex mcp add` makes of a config, for tests where no Codex is
// installed. Each gives the bytes the real one writes; codex-config test files
// compare the one on this computer with them.

/** Codex's own text for a server added with one environment variable. */
export const addedServer = (name, token) =>
  `[mcp_servers.${name}]\ncommand = "npx"\nargs = ["${name}"]\n\n[mcp_servers.${name}.env]\n${name.toUpperCase()}_TOKEN = "${token}"\n`;

/** Releases after 0.150 keep every comment, and the one at the end stays last. */
export function keepingComments(content, added) {
  const [, before, last] = /^([\s\S]*?)((?:#[^\n]*\n)*)$/.exec(content);
  return `${before}\n${added}${last}`;
}

/** Releases up to 0.150 write every server again and drop the comments in front
 * of its table; only the one at the end stays. */
export function droppingComments(content, added) {
  const [, before, last] = /^([\s\S]*?)((?:#[^\n]*\n)*)$/.exec(content);
  return `${before.replace(/(?:#[^\n]*\n)+(?=\[mcp_servers\.)/g, "")}\n${added}${last}`;
}
