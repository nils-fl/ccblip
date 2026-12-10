# ccblip

A fast, native status line for [Claude Code](https://claude.com/claude-code). It reads the status JSON
Claude Code sends on stdin and prints one colored line. It spawns no subprocesses and makes no network calls
(about 3 ms per render).

![ccblip demo: colors turn yellow then red as usage grows, segments drop as the terminal narrows](demo/ccblip.gif)

Example output:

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
| Workflow | `󰄬 workflow` if a `.ai/` directory exists at or above the cwd (below `$HOME`), else `proto` (a personal project convention; ignore it if you don't use one) |
| Session links | Other Claude sessions this one messaged (`→name`), got messages from (`←name`) or both (`⇄name`) in the last 30 minutes, with a dot: `●` busy, `◐` waiting, `○` idle, none if not running. Read from the transcript and `~/.claude/sessions`; hidden when there are none |
| Cost / lines | `cost.total_cost_usd` (`$1.42`) and `+added -removed` lines; omitted when zero |
| Worktree | `⎇ <name>` appended to the branch when `worktree.name` is set |
| Vim mode | `NORMAL` / `INSERT` when `vim.mode` is set |
| 5h / 7d usage | `rate_limits.five_hour` / `seven_day` (percent and time until reset); omitted if absent |

Context and usage percentages turn yellow at 70% and red at 90%.

Missing fields drop their segment. Invalid input prints `ccblip: no data`. The exit code is always 0.
The right-hand usage group is pushed to the right edge, using `COLUMNS` or the tty width minus 40.
When that budget is too small, segments are dropped in this order until the line fits: reset timers, cost and
lines, workflow and session links, effort, vim mode, 7d usage. Model, context, branch and 5h usage are always kept.

## Performance

About 3 ms per render on an M-series Mac. Almost all of that is the OS starting a process: an empty Rust
program takes the same time, and the rendering itself (JSON parse, branch lookup, formatting) is well under
0.1 ms. Session links add about 0.1 ms per render: the transcript is scanned incrementally and
remembered in `~/.cache/ccblip/`, so only the first render of a session reads it (a few ms per 5 MB, capped to
the last 32 MB). Reproduce with `python3 bench/bench.py` after building.

## Install

```sh
cargo build --release
cp target/release/ccblip ~/.local/bin/
```

In `~/.claude/settings.json`:

```json
"statusLine": {
  "type": "command",
  "command": "/Users/you/.local/bin/ccblip",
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

Regenerate the demo GIF (needs [VHS](https://github.com/charmbracelet/vhs) and a Nerd Font):

```sh
cargo build --release && vhs demo/demo.tape
```

## License

MIT, see [LICENSE](LICENSE).
