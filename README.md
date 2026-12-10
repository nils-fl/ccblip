# ccline

A fast, native status line for [Claude Code](https://claude.com/claude-code). It reads the status JSON
Claude Code sends on stdin and prints one colored line. It spawns no subprocesses and makes no network calls
(about 3 ms per render).

```
Opus 5.5 | high | 󰍛 23.4% |  main | 󰄬 workflow          󰔟 34.0% 2h14m | 󰃭 39.0% 4d15h5m
```

## Segments

| Segment | Source |
| --- | --- |
| Model | `model.display_name` |
| Effort | `effort.level`, else `effortLevel` in `~/.claude/settings.json`, else `default` |
| Context | `context_window.used_percentage`, else computed from `current_usage` / `context_window_size` |
| Git branch | read from `.git/HEAD` (worktrees and detached HEAD supported), `no git` outside a repo |
| Workflow | `󰄬 workflow` if a `.ai/` directory exists at or above the cwd (below `$HOME`), else `proto` |
| 5h / 7d usage | `rate_limits.five_hour` / `seven_day` (percent and time until reset); omitted if absent |

Missing fields drop their segment. Invalid input prints `ccline: no data`. The exit code is always 0.
The right-hand usage group is pushed to the right edge, using `COLUMNS` or the tty width minus 40.

## Install

```sh
cargo build --release
cp target/release/ccline ~/.local/bin/
```

In `~/.claude/settings.json`:

```json
"statusLine": {
  "type": "command",
  "command": "/Users/you/.local/bin/ccline",
  "padding": 0,
  "refreshInterval": 10
}
```

## Develop

```sh
cargo test
echo '{"model":"Opus 5.5","workspace":{"current_dir":"."}}' | cargo run -q
```

Colors are the Nord constants at the top of `src/main.rs`.
