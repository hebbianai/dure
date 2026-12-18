/** Shell functions for a script that reads a host's home: `present` says that
 * something is at a path, a dangling link included; `folder` that a folder is
 * there and can be read; and `closed` that a folder in the home, or one on the
 * way to it, is there and can't be. A path no `closed` folder leads to and
 * that isn't `present` is really not there. */
export const HOST_PATH_CHECKS = `present() { [ -e "$1" ] || [ -L "$1" ]; }
folder() { [ -d "$1" ] && [ -r "$1" ] && [ -x "$1" ]; }
closed() {
  [ "$1" = "$HOME" ] && { ! folder "$HOME"; return; }
  way=$HOME
  rest=\${1#"$HOME"/}
  while :; do
    way="$way/\${rest%%/*}"
    present "$way" && ! folder "$way" && return 0
    case "$rest" in */*) rest=\${rest#*/};; *) return 1;; esac
  done
}
`;
