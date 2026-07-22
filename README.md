# Shellnote

Shellnote is a small, local-first terminal notepad written in Rust. It takes
over the current terminal, uses familiar Neovim-style controls, and stores
notes in a local SQLite database.

Shellnote is currently an early Linux-focused project. The database format may
evolve while the editor is under active development.

## Features

- Modal Normal, Insert, Visual, Visual Line, and Command modes.
- Responsive word wrapping with navigation across visual wrapped rows.
- Automatic idle saving and a final save on exit.
- SQLite storage with titles, creation dates, and modification dates.
- Note browsing, title/date finding, and live body search.
- Configurable keybindings and selectable colour themes.
- Session undo, redo, and an internal Neovim-style yank register.
- Thirty-day soft deletion before automatic database cleanup.

Edits are automatically saved after two seconds without typing. Shellnote also
attempts a final save when you quit or the process receives a termination
signal. If the current note is empty or contains only whitespace when Shellnote
closes, that note is deleted instead.

The editor reads the current terminal dimensions whenever it draws. Text wraps
to the available width and reflows immediately when the terminal is resized.
Up and Down navigate these visual wrapped rows without inserting real newlines.

## Keys

| Key | Action |
| --- | --- |
| `i` | Enter insert mode |
| `o` | Open a new line below the cursor and enter insert mode |
| `Esc` or `Ctrl+C` | Return to normal mode |
| `v` | Start character-wise visual selection |
| `Shift+V` | Start line-wise visual selection |
| `d` | Delete the active visual selection |
| `y` | Yank the active visual selection into Shellnote's register |
| `p` | Paste the last yank after the cursor, or below for line-wise yanks |
| `dd` | Delete the current line and place it in Shellnote's register |
| `h/j/k/l` or arrows | Move the cursor |
| `:w` | Save the current note |
| `:wq` | Save and return to the shell |
| `:new` | Create a new note |
| `:theme` | Cycle the background theme |
| `\\fb` | Browse every saved note |
| `\\ff` | Find notes by name, created date, or modified date |
| `\\fg` | Live grep for keywords inside note bodies |
| `Shift+R` | Rename the highlighted note in the directory |
| `Delete`, then `y` | Archive the highlighted note in `\\fb` for 30 days |
| `u` | Undo the last edit group |
| `Ctrl+R` | Redo the last undone edit group |

An insert-mode session is one undo step, and deleting a visual selection is one
undo step. Undo history is kept for the current Shellnote session.

Yanks use an internal register for the current Shellnote session, like Neovim's
default unnamed register. They do not alter the desktop clipboard.

## Keybindings

On first launch, Shellnote creates an editable keybinding file at:

```text
~/.config/shellnote/keybindings.toml
```

Keys use names such as `Esc`, `Enter`, `Left`, and `C-r`. Multi-key sequences
such as `\\fb`, `\\ff`, and `\\fg` can also be changed there. Restart
Shellnote after editing the file to reload the bindings.

Every note stores both its creation time and its latest modification time in
SQLite. Finder results display the local creation date. Date searches use ISO
fragments such as `2026-07-22`, `2026-07`, or `18:30`.

Archived notes are hidden immediately. On startup, Shellnote permanently
deletes archived database entries older than 30 days.

When creating a note, press `Enter` without a title to use the current date and
time. In the note browser, start typing to search both titles and note bodies.

## Installation

Install a Rust toolchain, clone the repository, and run:

```sh
cargo install --path .
```

Cargo normally installs the executable to `~/.cargo/bin/shellnote`. Ensure that
directory is on your Zsh path:

```zsh
export PATH="$HOME/.cargo/bin:$PATH"
```

Then launch it from any prompt:

```sh
shellnote
```

If you want an even shorter command, add this to `~/.zshrc`:

```zsh
alias n='shellnote'
```

The SQLite database is stored under your operating system's local user-data
directory. On Linux this is normally:

```text
~/.local/share/shellnote/notes.sqlite3
```

Shellnote never stores your note database inside the source repository.

## Development

Run the local verification suite before submitting a change:

```sh
cargo fmt --check
cargo test
cargo clippy --all-targets --all-features -- -D warnings
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for the contribution workflow.

## Licence

Shellnote is available under the [MIT Licence](LICENSE).
