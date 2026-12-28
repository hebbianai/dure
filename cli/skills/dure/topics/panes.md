# Dure: panes

Spaces and panes belong to the Dure app that is open on this computer, not to
a backend. `dure client --help` lists the commands; `dure client pane --help`,
`dure client space --help` and `dure client project --help` have the options
and what each receipt confirms. Without an app on this computer they answer
`client_unavailable`.

## Show the person a file

```sh
dure client pane open file ./report.html              # beside your pane
dure client pane open file ./report.md --space Review
dure client pane open file ./screenshot.png --window  # one large window, in front of them
```

Write a page, report, chart or image to a local file and open it this way: it
needs no sign-in, where a hosted link opens only for the account that
published it. Markdown and HTML open rendered. An HTML preview runs no
scripts, submits no forms and follows no links to other pages, so put what
the page needs
(styles, tables, inline SVG charts) into the one file; images beside it load.
Use `--window` when they should look now: a screenshot, a recording, a PDF.
After you change a file, open it again to show the new version. The receipt
confirms where the file was placed, not that it could be read. An agent
without a shell uses the MCP tool `app_file_present`.

On a server there is no app, and the command says so. Link the file in your
answer instead, with its absolute path as the text too:

```md
[/srv/out/report.csv](/srv/out/report.csv)
```

In a Space, the person clicks it in Chat, or the path in a terminal with Cmd
(Ctrl on Windows and Linux), and the file opens in the app, read from your
computer; elsewhere, as on the phone, they read the path. Add `:12` for a
line. A path with spaces opens from Chat only and goes in
angle brackets, `[/srv/a b.csv](</srv/a b.csv>)`; a Windows path takes
forward slashes, `C:/out/report.csv`.

## Spaces and panes

```sh
dure client observe --json                          # windows, Spaces and panes, with their IDs
dure client space create --name "Review" --json     # in the background; --select shows it
dure client pane split SESSION_ID --reference-panel-id PANE_ID --direction right
dure client pane move PANE_ID --from-space-id SPACE_ID --space-id SPACE_ID
dure client pane close PANE_ID --space-id SPACE_ID --yes
dure client pane close --space-id SPACE_ID --exited  # lists panes whose session exited; --yes closes them
```

Take IDs from `dure client observe`, or from `dure spaces show SPACE_ID`,
which lists each pane with whether its session is alive; don't guess a Space
from its number on screen. Closing a pane never stops its agent, and
`--exited` leaves every pane whose session may still run. After an unclear
answer, look with `client observe` before you do it again. A pane shown as
`detached` only shows no terminal now: `dure ls` says how its session is.

`dure client pane state PANE_ID --json` lists what a pane can do, and
`dure client pane act PANE_ID ACTION` does it; `refresh` on an agent's pane
is the app's Refresh. The phone simulator is driven this way too:
`dure skills get dure mobile`.

## A folder for the app

`dure client project add /repo --space SPACE` adds a folder to the app, and
makes no pane, session or worktree. A backend that starts agents there has to
know the folder too: the receipt says whether it does and, if not, prints the
`dure projects register` command, which `--register-backend` runs for you.
`dure client workspace open PANE_ID --space-id SPACE_ID --target cursor` opens
a pane's folder or worktree in an editor.
