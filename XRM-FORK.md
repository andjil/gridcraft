# xrm fork of gridcraft

This is `andjil/gridcraft`, a fork of [storytold/gridcraft](https://github.com/storytold/gridcraft) that is
**not** meant to be merged upstream. Branch `main` tracks upstream untouched; branch `xrm-host`
carries the fork's change on top of an upstream release tag and is what gets built.

## What the fork changes

Upstream ships the host bridge (`apps/gridcraft-web/src/host.rs`) on `craft-web-host`
(storytold/craft-libs), whose `?host=parent` transport admits only a same-origin parent. The fork
adds `apps/gridcraft-web/src/xrm_host.rs`: a `Link` with the `Host` methods the bridge calls, which
for `?host=parent` uses its own `postMessage` transport that also works from an opaque (sandboxed)
origin and carries the xrm additions (`protocol` in `ready`, `gridcraft:command` → `gridcraft:result`,
`gridcraft:saved` / `gridcraft:save-failed`); `data-host="page"` stays the crate's `Host`. In `host.rs` the
bridge holds a `Link` instead of a `Host` (a few marked `xrm` lines) and a self-contained section
at the end, marked `xrm host extension`, runs the parent's commands (`host.save`, `host.state`, or
any of the app's own command ids) and applies its save confirmations. `SaveTarget` posts to `"*"` from an opaque origin. `main.rs` declares the
module.

Nothing else: no asset, no crate below the web app, no behaviour outside `?host=parent`. Without
that flag the app is upstream's.

## Why

The xrm platform embeds the web build in a sandboxed iframe (no `allow-same-origin`) and stores
documents itself. The bridge lets the page open a file into the editor, receive every file the
editor would download, drive the editor through its own commands (`<app>:command` →
`<app>:result`) and confirm or refuse a stored save (`<app>:saved` / `<app>:save-failed`), which is
what a host-driven autosave needs. The protocol: `docs/craft-host-protocol.md` in the xrm
repository (rxrmserver).

## Pulling upstream

From the rxrmserver repository: `scripts/craft/sync.sh fetch`, `rebase [tag]`, `check`, `build`,
`patches`, `push`. A rebase conflict can only be in the marked lines of `host.rs` (and `web.rs`);
`xrm_host.rs` is a file upstream does not have. When upstream's `craft-web-host` changes `Host`'s
methods or `Message`, follow them in `Link`. The bridge uses only the public API the app's own
control channel, CLI and MCP use (`app.run`, the `Services` / `Files` hooks), the most stable
surface the project has.

## Licence and marks

MIT OR Apache-2.0, as upstream. The ArtCraft and gridcraft marks are upstream's trademarks; a build
of this fork must not use them (the build step drops the brand icon).
