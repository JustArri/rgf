# Terminal UI

When both stdin and stdout are terminals, rgf asks its questions in a terminal
UI. Otherwise it reads the answers from stdin, line by line, like omgf.

Questions are drawn below the cursor; once answered they collapse to one line
(`✔ question answer`).

| Key          | Action                                   |
|--------------|------------------------------------------|
| ↑ / ↓        | move                                     |
| 1–9          | pick a menu item directly                |
| Enter        | confirm                                  |
| Esc          | cancel, or go back from a nested field   |
| Ctrl-C       | stop rgf                                 |

In the changelog form, Tab and Shift-Tab change the kind of the entry (Added,
Changed, Deprecated, Removed, Fixed, Security), Enter adds it, ↑ moves to the
entries to edit (Enter) or remove (Del) them, and Enter on an empty line
finishes. Esc cancels the whole operation.

Cancelling a question exits with code 1. With `-f`, the stashed changes are
restored first.

`-y` answers yes to confirmations and takes the preselected item of menus.
Changelog entries are still asked for, and the approval of a version script
from `.rgf.toml` is never answered by `-y`.
