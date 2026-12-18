# Preview dev demo

`demo.html` is a standalone browser page for checking the preview frontend. It
is **not** referenced by `index.html` or the app; nothing here ships as part of
the preview runtime. Open it directly from Finder or from a terminal:

```sh
open resources/preview/dev/demo.html
```

No server or network connection is required for the preview itself. The remote
image at the bottom is a deliberate placeholder and will show its alt text when
offline.

## What to try

- The page renders representative Markdown-generated HTML: headings, a table,
  a task list, blockquote, links, code fences in all required highlight.js
  languages, inline/block math, Mermaid, and a remote image.
- `浅色` / `深色` re-render the fixture with the other theme. Highlight.js
  colors and Mermaid colors change too.
- `检查当前渲染` prints a PASS/FAIL report in the panel above the content. The
  report covers sample text, highlighted code, required highlight.js languages,
  KaTeX, Mermaid SVG (including labels and no HTML-label foreign objects),
  fallback for broken math/diagrams, and that math is not applied inside
  `code`/`pre`.
- `陈旧渲染测试` sends two overlapping renders, then re-sends the older
  `requestId` after the fresher one. It verifies that the final content is still
  the fresher render and that no `rendered` message was sent for the stale one.
- `滚动到 50%` exercises `window.tiemo.scrollToRatio(0.5)`.
- Clicking the external link in the content does not navigate away; it logs an
  `openLink` message. Clicking the in-page `#demo-table` link uses normal
  fragment navigation. Expand the message log at the bottom to inspect `ready`,
  `rendered`, `openLink`, and `log` messages.
- The fixture deliberately contains two invalid formulas and one invalid
  Mermaid diagram. Their error log entries and source-preserving fallback badges
  are expected; the other formulas/diagrams must still render.

## How the demo observes messages

The app runs in a WKWebView with `window.webkit.messageHandlers.tiemo`. A normal
browser page has no such bridge, so `preview.js` also dispatches each message as
a `tiemo:message` event on `document` when the bridge is absent. `demo.js` uses
that event only for this dev page; the production path still calls the native
`postMessage` bridge.

`demo.js` is loaded before `preview.js` so it can observe the `ready` message
(which is sent at DOMContentLoaded). Both scripts are deferred and the page has
no inline scripts.

Note that the demo's content is entirely static fixture HTML; it does not
attempt to emulate the Rust sanitizer. The real app must only pass sanitized
fragments to `window.tiemo.render`.
