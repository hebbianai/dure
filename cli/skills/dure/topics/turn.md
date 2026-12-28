# Dure: turn

## Take turns on heavy builds and tests

When several agents build or test on one computer at the same time, wrap heavy
commands with `dure turn --` so they take turns instead of slowing each other
and the person's apps down:

```sh
dure turn -- pnpm test
dure turn -- cargo test -p my-crate
dure turn --list            # who runs and who waits, and the current limit
dure turn --limit 2         # override the automatic hardware limit (1-64)
dure turn --limit auto      # restore the default from processors and memory
```

Use it for compilation, linking, full test suites, bundler builds and other
CPU- or memory-heavy commands. Quick commands (`git`, single-file reads or
small checks) do not need a turn.

`dure turn` passes stdin, stdout, stderr, exit code and Ctrl+C through as if
the command ran alone, without a shell. It prints one line on stderr when it
waits (`Waits for 1 other heavy command (2 min) — ...`) and nothing extra when
it runs at once. A turn ends automatically when its process exits, crashes or is
killed; a nested `dure turn` inside a running turn does not wait for itself;
and without a running local backend the command runs at once with one line on
stderr.
