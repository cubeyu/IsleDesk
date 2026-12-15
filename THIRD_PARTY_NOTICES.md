# Third-party notices

## Muelle

`tools/spike/dcomp-glass/src/bin/muelle_glass.rs` is a port of the glass spike of
**Muelle**, used here to obtain a working Windows compositor (DComp) host-backdrop
path — window styles, DWM opt-in order, `DesktopWindowTarget` creation and the
message loop are reproduced from upstream.

- Upstream: https://github.com/crafter-station/Muelle
- Files consulted: `spikes/src/bin/spike_glass.rs`, `apps/dock/src/gfx/backdrop.rs`,
  `crates/muelle-search/src/surface.rs`, `crates/muelle-shell/src/system.rs`
- License: MIT

```
MIT License

Copyright (c) 2026 Muelle contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

What is ours: the panel geometry (495x155 DIP, radius 16 DIP at 150% DPI), removal of
upstream's demo icon row and click-target square, the `WM_ISLEDESK_QUIT` handler, the
`seconds` argument, and all capture/measurement tooling under `tools/qa`, `tools/spike`.

## Projects deliberately **not** copied

- **Seelen-UI** — AGPL-3.0. Copying code into this MIT repository would relicense the
  whole product. Behaviour was observed only.
- **MyDockFinder** — closed source. Behaviour was observed only.

## Other

`tools/spike/wgcap` uses the `windows` crate (MIT/Apache-2.0) from Microsoft.