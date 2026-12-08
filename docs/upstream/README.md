# Patches for upstream pippin

The commits for upstream and the pull request texts: `pull-requests.md` (2026-12-08). The rest of this file is history.

Since ADR 0007, pippin changes are commits on branch `screenpane` of the fork. The patch below is also commit
`bcaeb73` there; the curtain change is `284b3a8`. This folder keeps the history and the to-do list.

We never edit `vendor/pippin` (AGENTS.md). Changes we need in pippin are kept here as patch files, against the
pinned commit, until the user opens them as pull requests.

Check that a patch applies (does not change files):

```sh
cd vendor/pippin && git apply --check -p1 ../../docs/upstream/<patch>
```

| Patch | What | Why | State |
|---|---|---|---|
| `0001-dump-index.patch` | With `PIPPIN_DUMP_HEVC=<file>.hevc`, also write `<file>.idx`: one line per access unit, `tile offset length time_us`. | A dump without tile numbers can be decoded but its tiles cannot be placed. With the index, ScreenPane can replay real Apple streams in tests (`crates/screenpane-render/tests/pipeline.rs`, `replays_local_recordings`). | Applies to 5f3cc89 (checked 2026-11-23). Not compiled yet. |

To do (ADR 0006): make `DisplayRequest::MAX_BACKING` configurable; maybe configurable media ports.
Possible PR: `src/ui/render.rs` subtracts 0.5 from Cb/Cr; neutral 8-bit chroma is 128/255, so grey gets about
1 level of magenta (found by `cpu::tests` on 2026-11-23; our shader uses 128/255).
Also from `docs/testing.md`: guard `set_tcp_user_timeout` with `cfg(target_os = "linux")`.
