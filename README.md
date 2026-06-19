# rddupe

A fast, parallel duplicate-file finder with an interactive terminal UI.

`rddupe` walks a directory tree, groups files by size, then confirms true
byte-for-byte duplicates using a three-tier [Blake3](https://github.com/BLAKE3-team/BLAKE3)
hashing strategy. Confirmed duplicate groups appear in a live TUI where you can
queue copies for deletion or hard-linking and reclaim the space.

## How it works

Walking, hashing, and the UI all run concurrently, so confirmed duplicates start
showing up while the rest of the tree is still being scanned.

1. **Walk** — a pool of walk threads descends the tree, self-feeding subdirectories
   onto a shared queue. Each file's size is reported upstream.
2. **Size grouping** — a single coordinator thread maps `size -> paths`. Only when
   two or more files share a size does anything get hashed; a unique size can't have
   a duplicate.
3. **Three-tier hashing** — same-size files escalate through increasingly expensive
   hash tiers, and only files that collide at one tier advance to the next:
   - **Head** — hash the first 8 KiB. Cheaply rejects same-size-but-different files.
   - **Random** — hash a shared 1 MiB window. The coordinator draws *one* random
     offset per collision group and reuses it for every member, so identical files
     sample the exact same bytes and match. The window stays ≥ 1 MiB from each edge.
   - **Full** — hash the entire file. A match here is a confirmed duplicate.
4. **Confirm** — full-hash matches are emitted as confirmed duplicate groups and
   appear in the UI.

The walk pool size, hash pool size, and queue lifecycle are all derived from your
CPU count; the hash queue closes automatically once the walk finishes and every
in-flight hash drains.

## Install

Build from source with [Cargo](https://www.rust-lang.org/tools/install):

```
cargo build --release
```

The binary is produced at `target/release/rddupe`.

## Usage

```
rddupe [OPTIONS] [WORK_DIR]
```

`WORK_DIR` is the directory to scan (defaults to the current directory).

### Options

| Flag | Description |
| --- | --- |
| `-x`, `--exclude-dir <NAMES>` | Comma-separated directory names to skip anywhere in the tree (e.g. `node_modules,target,.venv`). The token `dev_dirs` expands to a built-in set of common build/env directories. |
| `--hidden` | Descend into hidden directories (names starting with `.`). Off by default. |
| `--no-min` | Track files of every size, dropping the default 1 MiB floor. By default, files smaller than 1 MiB are ignored as rarely worth de-duplicating. |
| `-h`, `--help` | Print help. |

The `dev_dirs` token expands to:

```
.venv  venv  env  __pycache__  .conda  conda  node_modules
.mypy_cache  .pytest_cache  .tox  target  dist  build
.git  .cargo  .gradle  .next  .cache
```

### Examples

Scan the current directory:

```
rddupe
```

Scan a project, skipping common build/env dirs:

```
rddupe -x dev_dirs ~/code/myproject
```

Scan everything, including hidden dirs and tiny files:

```
rddupe --hidden --no-min /data
```

## The interactive UI

The TUI has two panels — **Confirmed** duplicate groups and **Possible** (hash
candidates still being checked) — plus live counters for directories walked, files
found, files sized, and hash jobs in flight. Click a panel or press `Tab` to switch
focus; mouse support is on.

### Keys

| Key | Action |
| --- | --- |
| `Tab` | Switch the active panel |
| `↑` / `↓` | Move focus (one group / one row) |
| `PageUp` / `PageDown` | Move focus by 10 |
| `Home` / `g` | Jump to the top |
| `End` / `G` | Jump to the bottom |
| `s` / `S` | **Delete shallow** — keep the deepest copy, queue the rest (`s` = focused group, `S` = all groups) |
| `d` / `D` | **Delete deep** — keep the shallowest copy, queue the rest (`d` = focused group, `D` = all groups) |
| `l` / `L` | **Hard-link** — queue every copy in the group to share one inode (`l` = focused group, `L` = all groups) |
| `Shift+R` | **Run** — first press arms the confirm prompt, a second press commits the queued actions |
| `q` / `Esc` | Quit |

When ties occur at equal depth, the keeper is the file with the **shortest name**.

### What "run" does

`Shift+R` applies every queued action and reports the total bytes reclaimed:

- **Deletes** remove the flagged copies, keeping the chosen keeper per group.
- **Hard-links** replace each flagged copy with a link to the group's shallowest
  survivor so they share one inode. Linking is done safely — into a sibling temp
  path, then atomically renamed over the target — so the file is never momentarily
  missing. A source on another filesystem simply can't be linked, and the original
  is left untouched.

## Architecture

```
                 ┌──────────────┐
   crossterm ───▶│   UI thread  │  drains progress + confirmed dupes,
   key / tick    │ (run_ui)     │  renders the TUI, queues + runs actions
                 └──────┬───────┘
                        ▲
        progress, confirmed dupes (crossbeam channels)
                        │
   ┌──────────┐   sizes  ┌────────────────┐  hash jobs  ┌──────────────┐
   │  walk    │─────────▶│  coordinator   │────────────▶│  hash pool   │
   │  pool    │          │  (coop.rs)     │◀────────────│  (hash.rs)   │
   └────┬─────┘          │  size map +    │  hash results└──────────────┘
        │ self-feed      │  tier groups   │
        │ subdirs        └────────────────┘
        ▼
   walk queue
```

| File | Responsibility |
| --- | --- |
| `main.rs` | CLI parsing, channel/pool wiring, the UI event loop and action engine |
| `walk.rs` | `WalkWorker` + `WalkFilter` — directory traversal and the skip policy |
| `coop.rs` | The coordinator: size map, per-tier collision groups, tier escalation |
| `hash.rs` | `HashWorker` — the head / random / full Blake3 tiers |
| `worker.rs` | The `Worker` trait + thread-pool spawner |
| `ui.rs` | Pure rendering, sorting, and row building for the TUI |
| `protocol.rs` | The message types passed between threads |

A completion signal (`walk_pending` reaching 0) lets the coordinator close the hash
queue, drain every in-flight hash, and emit `Done` so the UI knows the scan is truly
finished.

## License

[MIT](LICENSE) © 2026 Eric Merritt
</content>
</invoke>
