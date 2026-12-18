/*
 * 铁墨 (Tiemo) preview frontend.
 *
 * Plain browser JavaScript: no modules and no build step. The native side loads
 * this file via loadFileURL and calls window.tiemo.render({ html, theme, requestId }).
 * Third-party code is only ever sourced from the local vendor/ directory.
 */
(function () {
  'use strict';

  var CONTENT_ID = 'content';

  var VENDOR = {
    highlight: 'vendor/highlight.js/highlight.min.js',
    katexJs: 'vendor/katex/katex.min.js',
    katexCss: 'vendor/katex/katex.min.css',
    katexAutoRender: 'vendor/katex/contrib/auto-render.min.js',
    mermaid: 'vendor/mermaid/mermaid.min.js'
  };

  var state = {
    content: null,
    runSeq: 0,
    latestRequestId: null,
    mermaidQueue: Promise.resolve(),
    mermaidSvgCache: new Map()
  };

  var scriptSrc = document.currentScript && document.currentScript.src;
  var ASSET_BASE = new URL('.', scriptSrc || window.location.href).href;

  /* ---------------------------------------------------------------------- */
  /* Messages, diagnostics, and CSP reporting                               */
  /* ---------------------------------------------------------------------- */

  function postToNative(message) {
    var bridge = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.tiemo;
    if (bridge && typeof bridge.postMessage === 'function') {
      try {
        bridge.postMessage(JSON.stringify(message));
        return;
      } catch (error) {
        if (window.console && console.error) {
          console.error('[tiemo] message bridge failed', message, error);
        }
      }
    }

    /* The standalone dev page has no WKWebView bridge. Make messages observable
       there without changing the production message protocol. */
    try {
      document.dispatchEvent(new CustomEvent('tiemo:message', { detail: message }));
    } catch (error) {
      if (window.console && console.error) {
        console.error('[tiemo] unable to deliver preview message', message, error);
      }
    }
  }

  function describeError(error) {
    if (error === null || error === undefined) return 'Unknown error';
    if (typeof error === 'string') return error;
    if (typeof error.message === 'string' && error.message) return error.message;
    try {
      return String(error);
    } catch (ignored) {
      return 'Unknown error';
    }
  }

  function clampText(value, max) {
    var text = String(value === null || value === undefined ? '' : value);
    if (text.length <= max) return text;
    return text.slice(0, Math.max(0, max - 1)) + '\u2026';
  }

  function reportLog(level, message, extra) {
    try {
      var payload = {
        type: 'log',
        level: level === 'warn' ? 'warn' : 'error',
        message: clampText(describeError(message), 4000)
      };
      if (extra) {
        Object.keys(extra).forEach(function (key) {
          if (extra[key] !== undefined && extra[key] !== null) {
            payload[key] = clampText(extra[key], 1000);
          }
        });
      }
      postToNative(payload);
    } catch (error) {
      if (window.console && console.error) {
        console.error('[tiemo] unable to report log', error);
      }
    }
  }

  window.addEventListener('securitypolicyviolation', function (event) {
    var blockedURI = event && event.blockedURI ? event.blockedURI : '(unknown)';
    var directive = event && (event.violatedDirective || event.effectiveDirective)
      ? (event.violatedDirective || event.effectiveDirective)
      : '(unknown)';
    reportLog(
      'error',
      'CSP violation: violatedDirective=' + directive + '; blockedURI=' + blockedURI,
      { blockedURI: blockedURI, violatedDirective: directive }
    );
  });

  window.addEventListener('error', function (event) {
    if (!event) return;
    var message = event.message || 'Uncaught error';
    if (event.error) message += ': ' + describeError(event.error);
    reportLog('error', message);
  });

  window.addEventListener('unhandledrejection', function (event) {
    reportLog('error', 'Unhandled promise rejection: ' + describeError(event.reason));
  });

  /* ---------------------------------------------------------------------- */
  /* Local vendor loading (lazy, deduplicated)                              */
  /* ---------------------------------------------------------------------- */

  var scriptLoads = Object.create(null);
  var styleLoads = Object.create(null);

  function assetUrl(path) {
    return new URL(path, ASSET_BASE).href;
  }

  function loadScript(path) {
    var url = assetUrl(path);
    if (scriptLoads[url]) return scriptLoads[url];

    var promise = new Promise(function (resolve, reject) {
      var script = document.createElement('script');
      script.async = true;
      script.src = url;
      script.setAttribute('data-tiemo-vendor', '');
      script.addEventListener('load', function () {
        resolve();
      }, { once: true });
      script.addEventListener('error', function () {
        script.remove();
        delete scriptLoads[url];
        reject(new Error('Unable to load ' + path));
      }, { once: true });
      document.head.appendChild(script);
    });

    scriptLoads[url] = promise;
    return promise;
  }

  function loadStyle(path) {
    var url = assetUrl(path);
    if (styleLoads[url]) return styleLoads[url];

    var promise = new Promise(function (resolve, reject) {
      var link = document.createElement('link');
      link.rel = 'stylesheet';
      link.href = url;
      link.setAttribute('data-tiemo-vendor', '');
      link.addEventListener('load', function () {
        resolve();
      }, { once: true });
      link.addEventListener('error', function () {
        link.remove();
        delete styleLoads[url];
        reject(new Error('Unable to load ' + path));
      }, { once: true });
      document.head.appendChild(link);
    });

    styleLoads[url] = promise;
    return promise;
  }

  function once(loader) {
    var pending = null;
    return function () {
      if (!pending) {
        pending = Promise.resolve().then(loader).catch(function (error) {
          /* Allow a later render to retry after a transient failure. */
          pending = null;
          throw error;
        });
      }
      return pending;
    };
  }

  var ensureHighlight = once(function () {
    return loadScript(VENDOR.highlight).then(function () {
      if (!window.hljs || typeof window.hljs.highlight !== 'function') {
        throw new Error('highlight.js did not initialize');
      }
    });
  });

  var ensureKatex = once(function () {
    return Promise.all([
      loadStyle(VENDOR.katexCss),
      loadScript(VENDOR.katexJs)
    ]).then(function () {
      if (!window.katex || typeof window.katex.render !== 'function') {
        throw new Error('KaTeX did not initialize');
      }
      return loadScript(VENDOR.katexAutoRender);
    }).then(function () {
      if (typeof window.renderMathInElement !== 'function') {
        throw new Error('KaTeX auto-render did not initialize');
      }
    });
  });

  var ensureMermaid = once(function () {
    return loadScript(VENDOR.mermaid).then(function () {
      if (!window.mermaid || typeof window.mermaid.render !== 'function' || typeof window.mermaid.initialize !== 'function') {
        throw new Error('Mermaid did not initialize');
      }
    });
  });

  /* ---------------------------------------------------------------------- */
  /* Content root and links                                                 */
  /* ---------------------------------------------------------------------- */

  function getContent() {
    if (!state.content) {
      state.content = document.getElementById(CONTENT_ID);
      if (state.content) {
        /* Capture so a descendant handler cannot accidentally let an external
           navigation start before Tiemo's link bridge sees the click. */
        state.content.addEventListener('click', handleContentClick, true);
      }
    }
    return state.content;
  }

  function handleContentClick(event) {
    if (!event || event.defaultPrevented) return;
    var content = state.content;
    if (!content) return;

    var target = event.target;
    if (target && target.nodeType !== 1) target = target.parentElement;
    if (!target || typeof target.closest !== 'function') return;

    var anchor = target.closest('a');
    if (!anchor || !content.contains(anchor)) return;

    var href = anchor.getAttribute('href');
    if (href === null) href = anchor.getAttribute('xlink:href');
    if (href === null) return;

    /* Let in-page anchors use the browser's native fragment navigation. */
    if (href.trim().charAt(0) === '#') return;

    event.preventDefault();
    postToNative({ type: 'openLink', url: href });
  }

  /* ---------------------------------------------------------------------- */
  /* render()                                                               */
  /* ---------------------------------------------------------------------- */

  function normalizeRequestId(value) {
    if (typeof value !== 'number' && typeof value !== 'string') return null;
    if (typeof value === 'string' && value.trim() === '') return null;
    var requestId = Number(value);
    return Number.isFinite(requestId) ? requestId : null;
  }

  function isCurrent(run) {
    return !!run && state.latestRequestId === run.requestId && state.runSeq === run.seq;
  }

  function finishRender(run) {
    if (!isCurrent(run)) return;
    postToNative({ type: 'rendered', requestId: run.requestId });
  }

  function render(payload) {
    var content = getContent();

    try {
      if (!content) {
        reportLog('error', 'Preview content root #content was not found');
        return;
      }
      if (!payload || typeof payload !== 'object') {
        reportLog('error', 'render: payload must be an object');
        return;
      }

      var requestId = normalizeRequestId(payload.requestId);
      if (requestId === null) {
        reportLog('error', 'render: payload.requestId must be a finite number');
        return;
      }

      /* Calls that arrive out of order must never replace a newer document. */
      if (state.latestRequestId !== null && requestId < state.latestRequestId) {
        return;
      }

      if (typeof payload.html !== 'string') {
        reportLog('error', 'render: payload.html must be a string');
        return;
      }

      var theme = payload.theme === 'dark' ? 'dark' : 'light';
      var fontSize = Number(payload.fontSize);
      if (Number.isFinite(fontSize) && fontSize >= 10 && fontSize <= 32) {
        document.documentElement.style.setProperty('--preview-font-size', fontSize + 'px');
      }
      var run = { requestId: requestId, seq: ++state.runSeq, theme: theme };

      state.latestRequestId = requestId;
      /* The theme is applied before the fragment is inserted. */
      document.documentElement.dataset.theme = theme;
      content.innerHTML = payload.html;

      var codeBlocks = findCodeBlocks(content);
      var mermaidBlocks = findMermaidBlocks(content);
      var mathLikely = hasMathText(content);

      var tasks = [];
      if (codeBlocks.length) tasks.push(enhanceCode(run, codeBlocks));
      if (mathLikely) tasks.push(enhanceMath(run));
      if (mermaidBlocks.length) tasks.push(enhanceMermaid(run, mermaidBlocks, theme));

      Promise.all(tasks).then(function () {
        finishRender(run);
      }, function (error) {
        if (isCurrent(run)) {
          reportLog('error', 'Preview render failed: ' + describeError(error));
          finishRender(run);
        }
      });
    } catch (error) {
      reportLog('error', 'Preview render failed: ' + describeError(error));
    }
  }

  /* ---------------------------------------------------------------------- */
  /* highlight.js                                                           */
  /* ---------------------------------------------------------------------- */

  function codeLanguage(code) {
    if (!code || !code.classList) return null;
    for (var i = 0; i < code.classList.length; i++) {
      var className = code.classList[i];
      if (className.indexOf('language-') === 0) {
        return className.slice('language-'.length).toLowerCase();
      }
    }
    return null;
  }

  function findCodeBlocks(content) {
    var nodes = content.querySelectorAll('pre > code');
    var blocks = [];
    for (var i = 0; i < nodes.length; i++) {
      var code = nodes[i];
      if (code.classList.contains('language-mermaid')) continue;
      if (code.classList.contains('mermaid')) continue;
      if (code.classList.contains('no-highlight') || code.classList.contains('nohighlight')) continue;
      if (code.closest('.no-highlight, .nohighlight, .tiemo-no-highlight')) continue;
      if (!code.textContent) continue;
      blocks.push(code);
    }
    return blocks;
  }

  async function enhanceCode(run, codeBlocks) {
    try {
      await ensureHighlight();
    } catch (error) {
      if (isCurrent(run)) {
        reportLog('error', 'highlight.js failed to load: ' + describeError(error));
      }
      return;
    }
    if (!isCurrent(run)) return;

    var hljs = window.hljs;
    for (var i = 0; i < codeBlocks.length; i++) {
      if (!isCurrent(run)) return;
      var code = codeBlocks[i];
      if (!code || !code.isConnected) continue;
      if (code.getAttribute('data-highlighted') === 'yes') continue;

      try {
        var language = codeLanguage(code);
        var result;
        if (language) {
          if (!hljs.getLanguage(language)) continue;
          result = hljs.highlight(code.textContent, { language: language, ignoreIllegals: true });
        } else {
          var source = code.textContent;
          if (source.length > 100000) continue;
          result = hljs.highlightAuto(source);
        }

        if (!result || typeof result.value !== 'string') continue;
        code.innerHTML = result.value;
        code.classList.add('hljs');
        code.setAttribute('data-highlighted', 'yes');
        if (!language && result.language) {
          code.setAttribute('data-detected-language', result.language);
        }
      } catch (error) {
        if (isCurrent(run)) {
          reportLog('error', 'highlight.js failed for a code block: ' + describeError(error));
        }
      }
    }
  }

  /* ---------------------------------------------------------------------- */
  /* KaTeX                                                                  */
  /* ---------------------------------------------------------------------- */

  var MATH_DETECT_RE = /\$\$[\s\S]+?\$\$|\\\[[\s\S]+?\\\]|\\\([\s\S]+?\\\)|\$(?!\$)[^$\n]+?\$/;

  var MATH_SKIP_SELECTOR = [
    'pre', 'code', 'kbd', 'samp', 'script', 'style', 'textarea', 'option',
    'svg', 'math', '.katex', '.tiemo-mermaid', '.tiemo-no-math', '.no-math'
  ].join(', ');

  /* A deliberately conservative "is math likely here?" check. It never looks
     inside code/pre (or SVG), so a $ in a code sample does not load KaTeX. */
  function hasMathText(content) {
    var walker = document.createTreeWalker(content, NodeFilter.SHOW_TEXT, null);
    var node;
    while ((node = walker.nextNode())) {
      var parent = node.parentElement;
      if (!parent) continue;
      if (parent.closest(MATH_SKIP_SELECTOR)) continue;
      if (MATH_DETECT_RE.test(node.nodeValue || '')) return true;
    }
    return false;
  }

  async function enhanceMath(run) {
    try {
      await ensureKatex();
    } catch (error) {
      if (isCurrent(run)) {
        reportLog('error', 'KaTeX failed to load: ' + describeError(error));
      }
      return;
    }
    if (!isCurrent(run)) return;

    var content = state.content;
    if (!content) return;

    try {
      window.renderMathInElement(content, {
        delimiters: [
          { left: '$$', right: '$$', display: true },
          { left: '\\[', right: '\\]', display: true },
          { left: '\\(', right: '\\)', display: false },
          { left: '$', right: '$', display: false }
        ],
        trust: false,
        /* Let auto-render catch ParseError and keep the raw source. The
           leftover-math pass below adds a visible inline error badge. */
        throwOnError: true,
        strict: 'ignore',
        errorColor: run.theme === 'dark' ? '#ff7b72' : '#cf222e',
        ignoredTags: [
          'script', 'noscript', 'style', 'textarea', 'pre', 'code', 'option',
          'svg', 'math', 'kbd', 'samp'
        ],
        ignoredClasses: [
          'tiemo-mermaid', 'tiemo-math-error', 'tiemo-no-math', 'katex',
          'katex-display', 'no-math'
        ],
        errorCallback: function (message, error) {
          if (isCurrent(run)) {
            reportLog('error', 'KaTeX: ' + clampText(String(message) + (error ? ' ' + describeError(error) : ''), 2000));
          }
        }
      });

      if (!isCurrent(run)) return;
      decorateMathErrors(content);
      annotateUnrenderedMath(content);
    } catch (error) {
      if (isCurrent(run)) {
        reportLog('error', 'KaTeX render failed: ' + describeError(error));
      }
    }
  }

  function decorateMathErrors(content) {
    var errors = content.querySelectorAll('.katex-error');
    for (var i = 0; i < errors.length; i++) {
      var errorElement = errors[i];
      if (!errorElement.parentNode) continue;
      var next = errorElement.nextElementSibling;
      if (next && next.classList && next.classList.contains('tiemo-math-error')) continue;

      var detail = errorElement.getAttribute('title') || 'Invalid formula';
      detail = detail.replace(/^ParseError:\s*/i, '').replace(/^KaTeX parse error:\s*/i, '');
      var summary = detail.replace(/\s+/g, ' ').trim();

      var note = document.createElement('span');
      note.className = 'tiemo-math-error';
      note.setAttribute('role', 'note');
      note.title = detail;
      note.textContent = '\u26a0 ' + (clampText(summary, 140) || 'Invalid formula');
      errorElement.insertAdjacentElement('afterend', note);
      errorElement.setAttribute('aria-label', 'Invalid formula: ' + detail);
    }
  }

  /* KaTeX auto-render cannot find a closing delimiter when braces are
     unbalanced (it tracks brace depth while scanning). Such a formula is left
     as raw text. Annotate those leftovers so a malformed formula still shows
     its source plus an inline error instead of silently disappearing. */
  var UNRENDERED_MATH_RE = /\$\$[\s\S]*?\$\$|\\\[[\s\S]*?\\\]|\\\([\s\S]*?\\\)|\$(?!\$)[^$\n]+?\$/g;
  var UNRENDERED_MATH_SKIP = MATH_SKIP_SELECTOR + ', .katex-error, .katex-display, .tiemo-math-error';

  function looksLikeMathSource(source) {
    var prefix = source.slice(0, 2);
    if (prefix === '$$' || prefix === '\\[' || prefix === '\\(') return true;
    return /[\\^_{}]/.test(source.slice(1, -1));
  }

  function createUnrenderedMathNote(source) {
    var note = document.createElement('span');
    note.className = 'tiemo-math-error';
    note.setAttribute('role', 'note');
    note.title = 'Unrendered math source (invalid TeX or unmatched delimiters). Source: ' + clampText(source, 500);
    note.textContent = '\u26a0 Math error';
    return note;
  }

  function annotateUnrenderedMath(content) {
    if (!content) return;

    var walker = document.createTreeWalker(content, NodeFilter.SHOW_TEXT, null);
    var textNodes = [];
    var node;
    while ((node = walker.nextNode())) {
      var parent = node.parentElement;
      if (!parent) continue;
      if (parent.closest(UNRENDERED_MATH_SKIP)) continue;
      if (!node.nodeValue) continue;
      textNodes.push(node);
    }

    for (var n = 0; n < textNodes.length; n++) {
      var textNode = textNodes[n];
      var value = textNode.nodeValue || '';
      if (value.indexOf('$') === -1 && value.indexOf('\\(') === -1 && value.indexOf('\\[') === -1) continue;

      UNRENDERED_MATH_RE.lastIndex = 0;
      var matches = [];
      var match;
      while ((match = UNRENDERED_MATH_RE.exec(value)) !== null) {
        if (match[0].length && looksLikeMathSource(match[0])) matches.push(match);
        if (match[0].length === 0) UNRENDERED_MATH_RE.lastIndex++;
      }
      if (!matches.length) continue;

      /* Work backwards so earlier matches keep their original indices. */
      for (var m = matches.length - 1; m >= 0; m--) {
        var end = matches[m].index + matches[m][0].length;
        var tail = textNode.splitText(end);
        if (tail.parentNode) {
          tail.parentNode.insertBefore(createUnrenderedMathNote(matches[m][0]), tail);
        }
      }
    }
  }

  /* ---------------------------------------------------------------------- */
  /* Mermaid                                                                */
  /* ---------------------------------------------------------------------- */

  function findMermaidBlocks(content) {
    var nodes = content.querySelectorAll('pre > code');
    var blocks = [];
    for (var i = 0; i < nodes.length; i++) {
      if (nodes[i].classList.contains('language-mermaid')) {
        blocks.push(nodes[i].parentElement);
      }
    }
    return blocks;
  }

  function enqueueMermaid(task) {
    var result = state.mermaidQueue.then(task, task);
    state.mermaidQueue = result.then(function () {}, function () {});
    return result;
  }

  /* Mermaid front matter and %%{...}%% directives are user-controlled config.
     Tiemo deliberately ignores them: diagrams are rendered with our fixed,
     strict configuration only. */
  function prepareMermaidSource(source) {
    var text = String(source === null || source === undefined ? '' : source).replace(/\r\n?/g, '\n');
    text = text.replace(/^---[ \t]*\n[\s\S]*?\n---[ \t]*(?:\n|$)/, '');
    text = text.replace(/^[ \t]*%%\{[\s\S]*?\}%%[ \t]*(?:\n|$)/gm, '');
    return text;
  }

  function mermaidConfig(theme) {
    return {
      startOnLoad: false,
      securityLevel: 'strict',
      suppressErrorRendering: true,
      htmlLabels: false,
      theme: theme === 'dark' ? 'dark' : 'default',
      fontFamily: '-apple-system, BlinkMacSystemFont, "Helvetica Neue", Helvetica, Arial, sans-serif',
      secure: [
        'secure', 'securityLevel', 'startOnLoad', 'maxTextSize', 'maxEdges',
        'suppressErrorRendering', 'htmlLabels', 'theme', 'themeCSS',
        'themeVariables', 'fontFamily', 'altFontFamily', 'flowchart', 'class',
        'look', 'layout', 'darkMode', 'deterministicIds', 'deterministicIDSeed',
        'logLevel', 'fontSize'
      ],
      flowchart: {
        htmlLabels: false,
        useMaxWidth: true
      },
      class: {
        htmlLabels: false,
        useMaxWidth: true
      }
    };
  }

  function markMermaidPending(pre) {
    if (!pre) return;
    pre.classList.add('tiemo-mermaid-pending');
    pre.setAttribute('aria-busy', 'true');
  }

  function fallbackMermaid(pre, message) {
    if (!pre || !pre.isConnected) return;
    pre.classList.remove('tiemo-mermaid-pending');
    pre.removeAttribute('aria-busy');
    pre.classList.add('tiemo-mermaid-error');

    var detail = String(message === null || message === undefined ? '' : message);
    var summary = detail.replace(/\s+/g, ' ').trim();
    var note = pre.nextElementSibling;
    if (note && note.classList && note.classList.contains('tiemo-diagram-error')) {
      note.title = clampText(detail, 4000);
      note.textContent = 'Mermaid error: ' + (clampText(summary, 240) || 'Unknown error');
      return;
    }

    note = document.createElement('div');
    note.className = 'tiemo-diagram-error';
    note.setAttribute('role', 'alert');
    note.title = clampText(detail, 4000);
    note.textContent = 'Mermaid error: ' + (clampText(summary, 240) || 'Unknown error');
    pre.insertAdjacentElement('afterend', note);
  }

  function removeMermaidScratch(id) {
    try {
      var candidates = [id, 'd' + id];
      for (var i = 0; i < candidates.length; i++) {
        var element = document.getElementById(candidates[i]);
        if (element && !(state.content && state.content.contains(element))) {
          element.remove();
        }
      }
    } catch (ignored) {
      /* Best-effort cleanup only. */
    }
  }

  var MERMAID_ALLOWED_TAGS = new Set([
    'svg', 'g', 'defs', 'title', 'desc', 'style',
    'path', 'rect', 'circle', 'ellipse', 'line', 'polyline', 'polygon',
    'text', 'tspan', 'textpath', 'a',
    'marker', 'pattern', 'clippath', 'mask', 'lineargradient',
    'radialgradient', 'stop',
    'filter', 'fegaussianblur', 'fedropshadow', 'femerge', 'femergenode',
    'feoffset', 'feflood', 'fecomposite', 'feblend', 'fecolormatrix',
    'fecomponenttransfer', 'fefunca', 'fefuncr', 'fefuncg', 'fefuncb',
    'femorphology', 'feturbulence', 'fedisplacementmap',
    'fespecularlighting', 'fediffuselighting', 'fedistantlight',
    'fepointlight', 'fespotlight', 'feconvolvematrix',
    'use', 'symbol', 'switch'
  ]);

  var MERMAID_DROP_ATTRIBUTES = new Set([
    'src', 'srcset', 'action', 'formaction', 'poster', 'ping', 'srcdoc',
    'codebase', 'archive', 'background', 'data', 'xml:base',
    'contenteditable', 'target', 'download'
  ]);

  var MERMAID_PAINT_ATTRIBUTES = new Set([
    'fill', 'stroke', 'filter', 'clip-path', 'mask', 'cursor',
    'marker-start', 'marker-mid', 'marker-end'
  ]);

  function isSafeMermaidHref(value, isAnchor) {
    var href = String(value === null || value === undefined ? '' : value).trim();
    if (!href) return false;
    if (href.charAt(0) === '#') return true;
    if (!isAnchor) return false;

    var scheme = /^([a-zA-Z][a-zA-Z0-9+.-]*):/.exec(href);
    if (!scheme) {
      /* A scheme-less href is a relative link. The preview never navigates;
         it hands the raw value to the native side, which validates URLs. */
      return true;
    }
    return /^(https?|mailto|tel)$/i.test(scheme[1]);
  }

  function sanitizeCssUrls(css) {
    return String(css).replace(/url\s*\(\s*(['"]?)(.*?)\1\s*\)/gi, function (match, quote, value) {
      return value.trim().charAt(0) === '#' ? match : 'none';
    });
  }

  function sanitizeCssText(css) {
    var text = String(css);

    /* External styles, bindings, and legacy script hooks are unnecessary in
       Mermaid's generated SVG stylesheet. Local url(#id) paint references stay. */
    text = text.replace(/@import[^;]*(?:;|$)/gi, '');
    text = text.replace(/@font-face\s*\{[^{}]*\}/gi, '');
    text = sanitizeCssUrls(text);
    text = text.replace(/expression\s*\(/gi, 'not-allowed(');
    text = text.replace(/javascript\s*:/gi, '');
    text = text.replace(/-moz-binding\s*:/gi, 'not-allowed:');
    text = text.replace(/behavior\s*:/gi, 'not-allowed:');
    return text;
  }

  function sanitizePaintValue(value) {
    if (!/url\s*\(/i.test(value)) return value;
    return sanitizeCssUrls(value);
  }

  /* Mermaid itself uses DOMPurify with securityLevel=strict. This is a second,
     SVG-focused allow-list pass so generated markup is safe before it is ever
     attached to the document. */
  function sanitizeMermaidSvg(root) {
    var elements = root.querySelectorAll('*');
    for (var i = 0; i < elements.length; i++) {
      var element = elements[i];
      var tag = String(element.localName || '').toLowerCase();

      if (!MERMAID_ALLOWED_TAGS.has(tag)) {
        element.remove();
        continue;
      }

      var attributes = Array.prototype.slice.call(element.attributes);
      for (var j = 0; j < attributes.length; j++) {
        var attribute = attributes[j];
        var name = String(attribute.name || '').toLowerCase();
        var localName = String(attribute.localName || name).toLowerCase();

        if (name.indexOf('on') === 0 || MERMAID_DROP_ATTRIBUTES.has(name)) {
          element.removeAttributeNode(attribute);
          continue;
        }

        if (localName === 'href') {
          if (!isSafeMermaidHref(attribute.value, tag === 'a')) {
            element.removeAttributeNode(attribute);
          }
          continue;
        }

        if (name === 'style') {
          var cleanStyle = sanitizeCssText(attribute.value);
          if (cleanStyle !== attribute.value) element.setAttribute('style', cleanStyle);
          continue;
        }

        if (MERMAID_PAINT_ATTRIBUTES.has(name)) {
          var cleanPaint = sanitizePaintValue(attribute.value);
          if (cleanPaint !== attribute.value) element.setAttribute(name, cleanPaint);
        }
      }

      if (tag === 'style') {
        var originalCss = element.textContent || '';
        var cleanCss = sanitizeCssText(originalCss);
        if (cleanCss !== originalCss) element.textContent = cleanCss;
      }
    }
  }

  function buildMermaidFigure(svgText) {
    var staging = document.createElement('div');
    staging.innerHTML = svgText;
    sanitizeMermaidSvg(staging);

    var svg = staging.querySelector('svg');
    if (!svg) throw new Error('Mermaid output did not contain an SVG element');

    var figure = document.createElement('div');
    figure.className = 'tiemo-mermaid';
    figure.setAttribute('data-tiemo-mermaid', '');
    figure.appendChild(svg);
    return figure;
  }

  async function enhanceMermaid(run, blocks, theme) {
    if (!isCurrent(run)) return;
    for (var p = 0; p < blocks.length; p++) markMermaidPending(blocks[p]);

    try {
      await ensureMermaid();
    } catch (error) {
      if (!isCurrent(run)) return;
      var loadError = describeError(error);
      reportLog('error', 'Mermaid failed to load: ' + loadError);
      for (var b = 0; b < blocks.length; b++) fallbackMermaid(blocks[b], loadError);
      return;
    }
    if (!isCurrent(run)) return;

    await enqueueMermaid(async function () {
      if (!isCurrent(run)) return;

      try {
        window.mermaid.initialize(mermaidConfig(theme));
      } catch (error) {
        var configError = describeError(error);
        reportLog('error', 'Mermaid failed to initialize: ' + configError);
        for (var c = 0; c < blocks.length; c++) fallbackMermaid(blocks[c], configError);
        return;
      }

      for (var i = 0; i < blocks.length; i++) {
        if (!isCurrent(run)) return;

        var pre = blocks[i];
        if (!pre || !pre.isConnected) continue;

        var code = pre.querySelector('code');
        if (!code) {
          fallbackMermaid(pre, 'Mermaid source is missing');
          continue;
        }

        var originalSource = code.textContent;
        var preparedSource = prepareMermaidSource(originalSource);
        var diagramId = 'tiemo-mermaid-' + run.seq + '-' + i;
        /* Identical diagram source at the same occurrence and theme is reused
           across preview refreshes. The old DOM is replaced wholesale, so
           reusing the SVG text does not duplicate ids. */
        var cacheKey = theme + '\u0000' + i + '\u0000' + preparedSource;
        var cachedSvg = state.mermaidSvgCache.get(cacheKey);

        try {
          var svgText = cachedSvg;
          if (typeof svgText !== 'string') {
            var result = await window.mermaid.render(diagramId, preparedSource);
            removeMermaidScratch(diagramId);

            if (!isCurrent(run)) return;
            if (!result || typeof result.svg !== 'string') {
              throw new Error('Mermaid returned no SVG');
            }
            svgText = result.svg;
            if (state.mermaidSvgCache.size >= 64) {
              var oldestKey = state.mermaidSvgCache.keys().next().value;
              state.mermaidSvgCache.delete(oldestKey);
            }
            state.mermaidSvgCache.set(cacheKey, svgText);
          }

          var figure = buildMermaidFigure(svgText);
          if (!pre.isConnected) continue;
          pre.replaceWith(figure);
        } catch (error) {
          removeMermaidScratch(diagramId);
          if (!isCurrent(run)) return;
          if (!pre.isConnected) continue;

          var detail = describeError(error);
          reportLog('error', 'Mermaid diagram failed: ' + detail);
          fallbackMermaid(pre, detail);
        }
      }
    });
  }

  /* ---------------------------------------------------------------------- */
  /* Scroll bridge                                                          */
  /* ---------------------------------------------------------------------- */

  function scrollToRatio(ratio) {
    var normalized = Number(ratio);
    if (Number.isNaN(normalized)) normalized = 0;
    if (normalized < 0) normalized = 0;
    if (normalized > 1) normalized = 1;

    var root = document.scrollingElement || document.documentElement;
    if (!root) return normalized;

    var maxScroll = Math.max(0, root.scrollHeight - window.innerHeight);
    window.scrollTo(0, Math.round(maxScroll * normalized));
    return normalized;
  }

  /* ---------------------------------------------------------------------- */
  /* Public API and lifecycle                                               */
  /* ---------------------------------------------------------------------- */

  window.tiemo = {
    render: render,
    scrollToRatio: scrollToRatio
  };

  var readySent = false;
  function announceReady() {
    if (readySent) return;
    readySent = true;
    postToNative({ type: 'ready' });
  }

  if (document.readyState === 'complete') {
    announceReady();
  } else {
    document.addEventListener('DOMContentLoaded', announceReady, { once: true });
  }

  /* Eagerly attach the delegated click handler; this does not load a library. */
  getContent();
})();
