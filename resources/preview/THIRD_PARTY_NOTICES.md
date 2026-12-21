# Third-party notices

The original source code and documentation of 铁墨 are licensed under the
MIT + NO CLAUDE License (MITNC-1.0) (see the `LICENSE` file in the project
root and in this app bundle; the license text is from
<https://github.com/the-shop/mitnc>). The third-party components listed below remain under their
own licenses; the project license does not limit rights granted under those
licenses.

The Tiemo (铁墨) preview contains the following unmodified third-party browser
assets. All of them are vendored under `resources/preview/vendor/`; nothing is
fetched from a CDN at runtime. Source maps are not shipped.

| Library | Exact version | License | Upstream project | Vendored files |
| --- | --- | --- | --- | --- |
| KaTeX | 0.19.1 | MIT | <https://github.com/KaTeX/KaTeX> | `vendor/katex/katex.min.js`, `vendor/katex/katex.min.css`, `vendor/katex/contrib/auto-render.min.js`, `vendor/katex/fonts/*`, `vendor/katex/LICENSE` |
| Mermaid | 11.12.0 | MIT | <https://github.com/mermaid-js/mermaid> | `vendor/mermaid/mermaid.min.js`, `vendor/mermaid/LICENSE` |
| highlight.js | 11.13.0 | BSD-3-Clause | <https://github.com/highlightjs/highlight.js> | `vendor/highlight.js/highlight.min.js`, `vendor/highlight.js/LICENSE` |

Exact source packages (npm registry tarballs):

- `katex@0.19.1` — integrity
  `sha512-jG8uKntjSEcm2EpQOh0XturpPuuC9r3Sq5HLHdsFdWZT27E672SF19QEi+of0/YeOy15lDgRhKvr5614uRrEfA==`
- `mermaid@11.12.0` — integrity
  `sha512-ZudVx73BwrMJfCFmSSJT84y6u5brEoV8DOItdHomNLz32uBjNrelm7mg95X7g+C6UoQH/W6mBLGDEDv73JdxBg==`
- `@highlightjs/cdn-assets@11.13.0` — integrity
  `sha512-MLjGCvvXhQmBPuCFA0UWl7FGwL8mAsHASG6XJ2PdEq2ZGy/bVwEZRejnUIWzvfbtxUFR0ULNYU0jaw6pHjYJPg==`

The upstream license texts are included verbatim next to the assets:

- [KaTeX LICENSE](vendor/katex/LICENSE) — MIT, Copyright (c) 2013-2020 Khan Academy and other contributors.
- [Mermaid LICENSE](vendor/mermaid/LICENSE) — MIT, Copyright (c) 2014 - 2022 Knut Sveidqvist.
- [highlight.js LICENSE](vendor/highlight.js/LICENSE) — BSD-3-Clause, Copyright (c) 2006, Ivan Sagalaev.

Mermaid's minified browser bundle also embeds license notices for the
third-party libraries it bundles (including DOMPurify, js-yaml, Lodash,
Cytoscape, and others); those notices are retained verbatim inside
`vendor/mermaid/mermaid.min.js`. The standalone `LICENSE` files above are the
upstream license texts for the three libraries as a whole.

## Highlight.js language coverage

The browser build `highlight.min.js` is the official common-language CDN build
from `@highlightjs/cdn-assets@11.13.0`; it registers 36 common languages
including all of these required by Tiemo:

`rust`, `javascript`, `typescript`, `python`, `json`, `yaml`, `toml`, `bash`,
`shell`, `xml` (HTML), `css`, `markdown`, `go`, `java`, `c`, `cpp`, `sql`.

`toml` is served by the official `ini` grammar's `toml` alias in this release;
it highlights TOML comments, keys, table headers, strings, and scalar values.
The required TOML class (`<code class="language-toml">`) is therefore handled
by highlight.js itself without a custom grammar.

## Frontend integration notes

- `resources/preview/index.html` loads only `preview.css` and `preview.js`
  initially. KaTeX, Mermaid, and highlight.js are loaded lazily from
  `resources/preview/vendor/` by `preview.js` only when the inserted fragment
  needs them. Tiemo's own code in `preview.js` is not a third-party component.
- The preview uses a system font stack (`-apple-system`, `SF Pro Text`,
  `PingFang SC`, etc. for text; `SF Mono`, `Menlo`, etc. for code). The only
  web fonts are the KaTeX fonts loaded on demand through KaTeX's CSS.
- Mermaid runs with a fixed configuration: `securityLevel: 'strict'`, HTML
  labels disabled where the diagram type supports it, no click callbacks, and
  no configuration accepted from the document. YAML front matter and
  `%%{...}%%` directives are stripped before rendering, and generated SVG is
  passed through a second allow-list sanitizer in `preview.js` before insertion.
- KaTeX is called through its official auto-render extension with
  `trust: false`, `throwOnError: true`, and the four delimiters `$...$`,
  `$$...$$`, `\(...\)`, and `\[...\]`. `pre` and `code` are excluded, so math is
  never rendered inside code samples. Parse errors are caught by auto-render and
  keep their raw source; a second pass finds those remnants (and formulas whose
  delimiters cannot be matched because of unbalanced braces) and adds a visible
  inline error badge. A failed formula therefore keeps its source and does not
  blank the page.

## Content Security Policy

`index.html` uses the following policy (meta tag, enforced before any resource
is requested):

```text
default-src 'none';
script-src 'self' file:;
style-src 'self' file: 'unsafe-inline';
img-src 'self' data: http: https:;
font-src 'self' file:;
connect-src 'none';
media-src 'none';
object-src 'none';
frame-src 'none';
child-src 'none';
worker-src 'none';
form-action 'none';
base-uri 'none';
manifest-src 'none';
```

Notes:

- `file:` is included for scripts, styles, and fonts because the app loads
  `index.html` itself with `loadFileURL` (`file://`). In WebKit, `'self'` alone
  is not a reliable match for local subresources of a file-origin document.
  Only the schemes explicitly listed here are allowed; there are no remote
  script/style/font sources.
- Inline styles (`'unsafe-inline'`) are allowed because KaTeX emits inline
  metric styles and Mermaid generates inline SVG styles. Inline scripts remain
  forbidden, and there is no `'unsafe-eval'`.
- Images may be `data:` URLs (the Rust side embeds local images this way) or
  `http:`/`https:` URLs for remote images. All connection APIs, frames, objects,
  workers, and form submission are denied. Remote images are the only network
  capability.
- The JavaScript bridge reports `securitypolicyviolation` events (including
  `blockedURI` and `violatedDirective`) to the native side as error logs.
- `frame-ancestors` is intentionally omitted because it is ignored when
  delivered via a `<meta>` policy.
- The dev page under `dev/` has its own similar policy for local testing and is
  not referenced by `index.html`.

## API summary

`preview.js` exposes exactly:

- `window.tiemo.render({ html, theme, requestId })`
- `window.tiemo.scrollToRatio(ratio)`

Messages sent through `window.webkit.messageHandlers.tiemo.postMessage`:

- `{ type: 'ready' }` once on DOMContentLoaded.
- `{ type: 'rendered', requestId }` after the latest render (including lazy
  libraries, math, and Mermaid) has settled.
- `{ type: 'openLink', url }` for non-fragment link clicks. `url` is the raw
  `href` value from the anchor; the native side should validate the URL scheme
  and may resolve relative links against the Markdown document. In-page
  `#fragment` links are not intercepted.
- `{ type: 'log', level, message }` for errors (CSP violations also carry
  `blockedURI` and `violatedDirective`).

`requestId` must be a finite number. The frontend treats request IDs as
monotonically increasing: a render whose `requestId` is lower than the latest
applied one is ignored completely, and a newer render invalidates the async
work of an older one. Only the latest request receives a `rendered` message.

For the standalone dev page, where no WKWebView message handler exists, the
same messages are re-emitted as `tiemo:message` events on `document` so the
demo can display them. This fallback does not run when the native handler is
present.
