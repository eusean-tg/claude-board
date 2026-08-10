# Claude Board

Tauri desktop app: React frontend in `client/`, Rust backend in `src-tauri/`, Mintlify docs in `docs/`.

This file is tracked and read by every contributor's agent. Keep it to repo-wide
conventions: no absolute paths that only exist on one machine, no personal tooling.
Per-developer agent config belongs in `.claude/`, which stays gitignored.

## This repo is independent

It began as a fork of `bahri-hirfanoglu/claude-board` and is now developed on its
own. Do not shape changes around what upstream would accept: no splitting work to
keep PRs reviewable for their maintainer, no matching their tooling, no holding
`main` clean for a `reset --hard upstream/main`.

`upstream` remains a remote for reference. Pull from it deliberately if something
lands there worth having; never reset onto it.

## Branch before changing anything

Create a feature branch off `main` before making changes. Do not commit directly to `main`.

```bash
git checkout -b fix/short-description main
```

## Package manager

Use pnpm. The version is pinned by `packageManager` in the root `package.json`;
`corepack enable pnpm` honours it. Both `pnpm-lock.yaml` files are committed and
`package-lock.json` is gitignored, so a stray one means npm was used by mistake.

There is no pnpm workspace. Root and `client/` are two independent dependency
trees, so `pnpm install` has to run in both — `pnpm run setup` does that.

pnpm 10 blocks dependency postinstall scripts unless the package is listed under
`pnpm.onlyBuiltDependencies`. Both the root and `client/package.json` list `esbuild`
there. A new dependency that needs its install script fails quietly until it is
added to the tree that depends on it.

## Rust formatting

The crate is rustfmt-formatted and CI gates on `cargo fmt --check`. Run
`cargo fmt` from `src-tauri/` before committing.

`cargo fmt` always formats the whole crate; the trailing `-- <files>` arguments
go to rustfmt as flags, not as a file filter. There is no way to format one file
through cargo, so keep the tree formatted rather than formatting on the side.

## Write every change for macOS, Windows and Linux

`.github/workflows/release.yml` builds `windows-latest` and `macos-latest`, so a
platform-specific break fails a release rather than showing up locally.

Local `cargo build`, `cargo test` and `cargo clippy` compile the host target only,
which means code behind `#[cfg(target_os = "windows")]` is never checked on a Mac.
Cross-compiling does not close the gap either: `cargo check --target
x86_64-pc-windows-msvc` fails in `ring`'s C build without the Windows SDK headers.
Audit Windows-gated code by reading it, and push a branch when certainty matters —
the release workflow's `windows-latest` job is the compiler of record.

Rules that follow from that:

- Spawn programs through `child_env`, never bare `Command::new`. Executable
  extensions come from `PATHEXT` on Windows, where npm ships `npx.cmd` rather than
  `npx.exe`, so a single hardcoded suffix finds nothing.
- Before deleting a `use std::process::Command`, search the file for remaining uses
  under `#[cfg(target_os = "windows")]`. They compile out on a Mac and break the
  Windows build. Fully-qualify those call sites instead.
- Keep `use std::os::windows::process::CommandExt` in any file calling
  `creation_flags`.
- Build paths with `PathBuf::join`, never string concatenation on `/`.
- Resolve the home directory from `USERPROFILE`, falling back to `HOME`.
- Gate platform-specific UI on `IS_MACOS` from `client/src/lib/tauriEvents.js`.
  macOS-only chrome — the traffic-light drag strip, the `pl-[78px]` header inset —
  must not render elsewhere.

## Commands

Run from the repo root:

| Command | Purpose |
| --- | --- |
| `pnpm run tauri:dev` | Full app: Rust backend plus the Vite dev server |
| `pnpm run client` | Vite dev server alone, without the desktop shell |
| `pnpm run build` | Production frontend build |
| `pnpm run test` | Vitest |
| `pnpm run lint` | ESLint |
| `pnpm run format:check` | Prettier |
| `pnpm run tauri:build` | Bundle a release `.app` |
| `pnpm run mcp:bundle` | Regenerate the MCP sidecar bundle |

There is no `dev` script at the root; `pnpm run dev` fails.

Rust, from `src-tauri/`:

```bash
cargo test
cargo clippy -- -D warnings
```

## What CI enforces

`.github/workflows/ci.yml` runs ESLint, Prettier, Vitest, the frontend build, `cargo check`, and `cargo clippy -- -D warnings`. Clippy warnings are errors there, so run clippy locally before pushing.

CI invokes Vite and cargo directly and never goes through Tauri's `beforeDevCommand`
or `beforeBuildCommand`, so a green CI run does not prove the app can be built.
`release.yml` uses `tauri-action`, which does run those hooks — a break in them
surfaces only when a tag is cut. Run `pnpm run tauri:build` before tagging.

`pnpm run tauri:dev` leaves a Vite child process holding port 5173 when its parent is killed. Kill the children too, or the next launch binds 5174 while the window still loads 5173 and renders blank.

## Localization

English is the only shipped locale, but the i18n machinery stays in place. Every
user-facing string still needs a key in `client/src/i18n/locales/en.js` and must
be read through `t()` — never hardcode display text in a component. Adding a
language should mean adding one locale file, not auditing every component.

Adding a locale: create `client/src/i18n/locales/{code}.js`, then add the import
and an entry to `locales` and `LANGUAGES` in `client/src/i18n/I18nProvider.jsx`.
The selector picks it up from there.

`docs/` is English-only. The landing page in `web/index.html` keeps its
`data-i18n` attributes and an empty `i18n` override registry for the same reason.

## Spawning external binaries

Spawn `claude`, `git`, and `gh` through `src-tauri/src/child_env.rs`, never `Command::new("claude")` directly:

```rust
let mut cmd = crate::child_env::claude_command();
```

A GUI app launched from Finder or the Dock inherits launchd's `PATH` — `/usr/bin:/bin:/usr/sbin:/sbin` — so `~/.local/bin`, where the Claude Code installer puts `claude`, and Homebrew's `/opt/homebrew/bin` are both invisible. `child_env` extends the search path and resolves the program to an absolute path.

`tauri dev` hides this class of bug entirely, because that process starts from a terminal and inherits the shell's `PATH`. Verify anything touching subprocess launching against a bundled build from `pnpm run tauri:build`.

## The MCP sidecar ships as a bundle

`src-tauri/resources/mcp-server.js` is the source. The shipped Tauri resource is
`mcp-server.bundle.js`, generated from it by `scripts/bundle-mcp.mjs` and gitignored.
Edit the source; never edit the bundle.

Both hooks in `tauri.conf.json` run `pnpm run mcp:bundle` first, so `tauri dev` and
`tauri build` regenerate it — and neither can start if `scripts/bundle-mcp.mjs` is
missing from the checkout.

The bundle exists because the sidecar runs under `node` from wherever the app is
installed. Its imports, `@modelcontextprotocol/sdk` and `zod`, are declared in the
root `package.json`, so Node resolves them by walking up to this repository's
`node_modules`. From `/Applications/Claude Board.app/Contents/Resources/resources/`
there is nothing to walk up to, and the server exits with `ERR_MODULE_NOT_FOUND`
before Claude can list a single tool. Inlining the dependencies removes the
resolution step.

Register tools through the local `tool()` wrapper in `mcp-server.js`, which throws
unless a tool is given a display name.

## Tauri permissions

Frontend IPC calls into core or plugin commands require an entry in `src-tauri/capabilities/default.json`. `core:default` grants only read-only window queries — anything that moves or resizes the window needs an explicit permission such as `core:window:allow-start-dragging`.

Commands this app defines and registers through `invoke_handler` are not permission gated, so prefer an app command over pulling in a plugin for one call.

`data-tauri-drag-region` without a value drags only when the mousedown target *is* that element. Use `data-tauri-drag-region="deep"` on a container whose children should also start a drag.

`src-tauri/gen/schemas/` is generated by `tauri-build` on every Rust build and is gitignored. Do not commit it or add it back to the index.

## The updater is off, and `tauri build` exits non-zero because of it

`tauri build` writes the `.app` and the `.dmg`, then fails with "A public key has
been found, but no private key" because `TAURI_SIGNING_PRIVATE_KEY` is unset. Both
bundles are already on disk at that point, so a complete, installable app is sitting
in `src-tauri/target/release/bundle/` despite the exit code.

`tauri-plugin-updater` stays registered and `updater:default` is granted in
`capabilities/default.json`, so the frontend's update banner and its events still
work. There is no automatic check on launch; `lib.rs` carries a comment at the point
it would go explaining why.

Turning it on needs a minisign keypair, `TAURI_SIGNING_PRIVATE_KEY` set at build
time, and a replacement `pubkey` in `tauri.conf.json` — the one there is inherited
from upstream and no key held here can satisfy it.

## Specs and plans

Specs, implementation plans, and design documents stay out of the repository. Keep
them in your own notes outside the tree. In particular, do not add them under
`docs/`, which is the shipped Mintlify site. This overrides the default save
location in the brainstorming and writing-plans skills.
