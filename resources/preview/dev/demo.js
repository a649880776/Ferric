/* Standalone demo/test driver for resources/preview/dev/demo.html.
 *
 * Not loaded by the app. It uses the same preview.js API as the app and
 * observes the same messages, falling back to the tiemo:message event that
 * preview.js emits when no WKWebView bridge is present.
 */
(function () {
  'use strict';

  var content = document.getElementById('content');
  var fixtureTemplate = document.getElementById('demo-payload');
  var fixtureHtml = fixtureTemplate ? fixtureTemplate.innerHTML.trim() : '';
  var statusEl = document.getElementById('demo-status');
  var checksEl = document.getElementById('demo-checks');
  var testResultEl = document.getElementById('demo-test-result');
  var logEl = document.getElementById('demo-log');
  var messageCountEl = document.getElementById('demo-message-count');

  var buttons = Array.prototype.slice.call(document.querySelectorAll('.demo-button'));
  var themeButtons = Array.prototype.slice.call(document.querySelectorAll('[data-set-theme]'));

  var requiredLanguages = [
    'rust', 'javascript', 'typescript', 'python', 'json', 'yaml', 'toml',
    'bash', 'shell', 'xml', 'html', 'css', 'markdown', 'go', 'java', 'c',
    'cpp', 'sql'
  ];

  var STALE_HTML = [
    '<h1 id="stale-heading">陈旧渲染（不应出现）</h1>',
    '<p>这个片段来自一个过期的 requestId。$$x^2$$</p>',
    '<pre><code class="language-mermaid">graph TD\n    S[stale] --&gt; T[old]</code></pre>'
  ].join('\n');

  var messages = [];
  var nextRequestId = 0;
  var activeRequestId = 0;
  var currentTheme = document.documentElement.dataset.theme === 'dark' ? 'dark' : 'light';
  var controlsEnabled = false;
  var busy = false;
  var started = false;
  var checkTimer = null;

  function clamp(value, max) {
    var text = String(value === null || value === undefined ? '' : value);
    return text.length <= max ? text : text.slice(0, Math.max(0, max - 1)) + '\u2026';
  }

  function updateThemeButtons() {
    for (var i = 0; i < themeButtons.length; i++) {
      var button = themeButtons[i];
      button.setAttribute(
        'aria-pressed',
        button.getAttribute('data-set-theme') === currentTheme ? 'true' : 'false'
      );
    }
  }

  function refreshControls() {
    for (var i = 0; i < buttons.length; i++) {
      buttons[i].disabled = !controlsEnabled || busy;
    }
  }

  function describeMessage(message) {
    if (!message || typeof message !== 'object') return clamp(message, 600);
    if (message.type === 'ready') return 'ready';
    if (message.type === 'rendered') return 'rendered requestId=' + message.requestId;
    if (message.type === 'openLink') return 'openLink url=' + clamp(message.url, 600);
    if (message.type === 'log') {
      var text = 'log[' + (message.level || 'info') + '] ' + clamp(message.message, 600);
      if (message.blockedURI) text += ' blockedURI=' + clamp(message.blockedURI, 200);
      if (message.violatedDirective) text += ' violatedDirective=' + clamp(message.violatedDirective, 200);
      return text;
    }
    try {
      return clamp(JSON.stringify(message), 600);
    } catch (error) {
      return clamp(String(message), 600);
    }
  }

  function refreshLog() {
    var lines = [];
    var start = Math.max(0, messages.length - 200);
    for (var i = start; i < messages.length; i++) {
      lines.push(describeMessage(messages[i]));
    }
    logEl.textContent = lines.join('\n');
    logEl.scrollTop = logEl.scrollHeight;
    messageCountEl.textContent = String(messages.length);
  }

  function onMessage(event) {
    var message = event.detail || {};
    messages.push(message);
    refreshLog();

    if (message.type === 'ready') {
      controlsEnabled = true;
      refreshControls();
      statusEl.textContent = 'ready 已收到，正在渲染示例…';
      if (!started) {
        started = true;
        renderFixture(currentTheme);
      }
      return;
    }

    if (message.type === 'rendered') {
      if (message.requestId === activeRequestId) {
        statusEl.textContent =
          '已渲染 requestId ' + message.requestId + ' · 主题 ' + document.documentElement.dataset.theme;
      }
      scheduleChecks();
      return;
    }

    if (message.type === 'openLink') {
      statusEl.textContent = '已拦截外部链接（openLink）：' + clamp(message.url, 180);
      return;
    }

    if (message.type === 'log' && message.level === 'error' && message.violatedDirective) {
      statusEl.textContent = 'CSP 违规：' + message.violatedDirective;
    }
  }

  function scheduleChecks() {
    if (checkTimer !== null) clearTimeout(checkTimer);
    checkTimer = setTimeout(function () {
      checkTimer = null;
      if (started) runChecks();
    }, 60);
  }

  function renderFixture(theme) {
    currentTheme = theme === 'dark' ? 'dark' : 'light';
    updateThemeButtons();

    if (!window.tiemo || typeof window.tiemo.render !== 'function') {
      statusEl.textContent = 'window.tiemo.render 不可用。';
      return 0;
    }

    activeRequestId = ++nextRequestId;
    statusEl.textContent = '渲染中 requestId ' + activeRequestId + '…';
    window.tiemo.render({
      html: fixtureHtml,
      theme: currentTheme,
      requestId: activeRequestId
    });
    return activeRequestId;
  }

  function mark(ok, label) {
    return (ok ? '\u2713 ' : '\u2717 ') + label;
  }

  function runChecks() {
    if (!content) return;

    var results = [];
    var h1 = content.querySelector('#demo-heading');
    results.push(mark(!!h1 && h1.textContent.indexOf('铁墨预览') !== -1, '示例文本（标题）'));

    var highlighted = content.querySelectorAll('pre code[data-highlighted="yes"]').length;
    results.push(mark(highlighted >= 16, '代码块高亮（' + highlighted + '/16）'));

    var tokenCount = content.querySelectorAll(
      '.hljs-keyword, .hljs-string, .hljs-attr, .hljs-title, .hljs-type, .hljs-number'
    ).length;
    results.push(mark(tokenCount > 0, 'highlight.js token（' + tokenCount + ' 个）'));

    var missing = requiredLanguages.filter(function (language) {
      return !(window.hljs && typeof window.hljs.getLanguage === 'function' &&
        window.hljs.getLanguage(language));
    });
    results.push(mark(missing.length === 0,
      '必需语言集（' + (missing.length ? '缺少 ' + missing.join(', ') : '全部可用') + '）'));

    var mathCount = content.querySelectorAll('.katex').length;
    var displayCount = content.querySelectorAll('.katex-display').length;
    results.push(mark(mathCount > 0 && displayCount > 0,
      'KaTeX 行内/块级公式（katex ' + mathCount + '，块级 ' + displayCount + '）'));

    var errorBadges = content.querySelectorAll('.tiemo-math-error').length;
    var errorSourcesRemain = content.textContent.indexOf('\\notacommand') !== -1 &&
      content.textContent.indexOf('\\frac{1}{') !== -1;
    results.push(mark(errorBadges >= 2 && errorSourcesRemain,
      '错误公式保留源码并显示行内错误（' + errorBadges + ' 个错误标记）'));

    var mermaidSvg = content.querySelector('.tiemo-mermaid svg');
    var mermaidIsClean = !content.querySelector(
      '.tiemo-mermaid script, .tiemo-mermaid foreignObject, .tiemo-mermaid [onclick]'
    );
    var mermaidLabels = Array.prototype.some.call(
      content.querySelectorAll('.tiemo-mermaid svg text'),
      function (text) { return text.textContent.indexOf('Markdown') !== -1; }
    );
    results.push(mark(!!mermaidSvg && mermaidIsClean && mermaidLabels, 'Mermaid SVG（标签可见、无脚本/HTML 标签）'));

    results.push(mark(
      !!content.querySelector('.tiemo-mermaid-error') && !!content.querySelector('.tiemo-diagram-error'),
      '错误 Mermaid 保留源码并显示错误'
    ));

    results.push(mark(
      !content.querySelector('pre .katex, code .katex'),
      'KaTeX 未进入 code/pre'
    ));

    results.push(mark(
      !!content.querySelector('table tbody tr') &&
        content.querySelectorAll('input[type="checkbox"]').length >= 2,
      '表格与任务列表'
    ));

    var passed = results.filter(function (line) { return line.charAt(0) === '\u2713'; }).length;
    checksEl.hidden = false;
    checksEl.textContent =
      '当前渲染检查（' + passed + '/' + results.length + ' 通过）\n' + results.join('\n');
  }

  function waitForRendered(requestId, timeoutMs) {
    return new Promise(function (resolve, reject) {
      var timer = setTimeout(function () {
        cleanup();
        reject(new Error('等待 requestId ' + requestId + ' 的 rendered 消息超时'));
      }, timeoutMs);

      function listener(event) {
        var message = event.detail || {};
        if (message.type === 'rendered' && message.requestId === requestId) {
          cleanup();
          resolve(message);
        }
      }

      function cleanup() {
        clearTimeout(timer);
        document.removeEventListener('tiemo:message', listener);
      }

      document.addEventListener('tiemo:message', listener);
    });
  }

  function delay(ms) {
    return new Promise(function (resolve) { setTimeout(resolve, ms); });
  }

  function setTestResult(ok, message) {
    testResultEl.hidden = false;
    testResultEl.className = 'demo-test-result ' + (ok ? 'ok' : 'fail');
    testResultEl.textContent = message;
  }

  async function runStaleTest() {
    if (!started || !window.tiemo) return;

    busy = true;
    refreshControls();
    testResultEl.hidden = true;
    statusEl.textContent = '正在执行陈旧渲染测试…';

    try {
      var staleId = ++nextRequestId;
      var freshId = ++nextRequestId;
      activeRequestId = freshId;

      var stalePayload = { html: STALE_HTML, theme: currentTheme, requestId: staleId };
      var freshPayload = { html: fixtureHtml, theme: currentTheme, requestId: freshId };
      var freshRendered = waitForRendered(freshId, 30000);

      /* The first render has async work in flight when the second arrives. */
      window.tiemo.render(stalePayload);
      window.tiemo.render(freshPayload);
      await freshRendered;
      await delay(600);

      var staleElementAfterPair = !!content.querySelector('#stale-heading');
      var staleRenderedMessages = messages.filter(function (message) {
        return message.type === 'rendered' && message.requestId === staleId;
      }).length;

      /* Re-sending an older requestId after the fresh render must be ignored. */
      window.tiemo.render(stalePayload);
      await delay(250);

      var staleElementAfterLateCall = !!content.querySelector('#stale-heading');
      var heading = content.querySelector('h1');
      var stillFixture = !!heading && heading.id === 'demo-heading';

      var ok = !staleElementAfterPair && !staleElementAfterLateCall &&
        stillFixture && staleRenderedMessages === 0;

      if (ok) {
        statusEl.textContent = '陈旧渲染测试通过：旧 requestId 未覆盖最新内容。';
        setTestResult(true,
          '陈旧渲染测试通过：旧 requestId 未覆盖最新内容，也未发出陈旧 rendered 消息。');
      } else {
        statusEl.textContent = '陈旧渲染测试未通过。';
        setTestResult(false,
          '陈旧渲染测试未通过：staleElementAfterPair=' + staleElementAfterPair +
          ', staleElementAfterLateCall=' + staleElementAfterLateCall +
          ', stillFixture=' + stillFixture +
          ', staleRenderedMessages=' + staleRenderedMessages);
      }
    } catch (error) {
      statusEl.textContent = '陈旧渲染测试失败。';
      setTestResult(false, '陈旧渲染测试失败：' + (error && error.message ? error.message : error));
    } finally {
      busy = false;
      refreshControls();
    }
  }

  document.addEventListener('tiemo:message', onMessage);

  if (content) {
    content.addEventListener('click', function (event) {
      var anchor = event.target && event.target.closest ? event.target.closest('a') : null;
      if (anchor && anchor.getAttribute('href') && anchor.getAttribute('href').charAt(0) === '#') {
        statusEl.textContent = '页内锚点跳转（原生行为）：' + anchor.getAttribute('href');
      }
    });
  }

  for (var i = 0; i < themeButtons.length; i++) {
    themeButtons[i].addEventListener('click', function (event) {
      if (!started) return;
      renderFixture(event.currentTarget.getAttribute('data-set-theme'));
    });
  }

  document.getElementById('demo-rerender').addEventListener('click', function () {
    if (started) renderFixture(currentTheme);
  });

  document.getElementById('demo-check').addEventListener('click', function () {
    runChecks();
    statusEl.textContent = '已重新检查当前渲染。';
  });

  document.getElementById('demo-stale').addEventListener('click', function () {
    runStaleTest();
  });

  document.getElementById('demo-scroll').addEventListener('click', function () {
    if (!started || !window.tiemo || typeof window.tiemo.scrollToRatio !== 'function') return;
    window.tiemo.scrollToRatio(0.5);
    statusEl.textContent = '已调用 scrollToRatio(0.5)。';
  });

  /* The ready message arrives at DOMContentLoaded from preview.js. If it was
     somehow missed, begin once the window has loaded and the API exists. */
  window.addEventListener('load', function () {
    if (controlsEnabled) return;
    if (window.tiemo && typeof window.tiemo.render === 'function') {
      controlsEnabled = true;
      refreshControls();
      if (!started) {
        started = true;
        statusEl.textContent = 'ready 消息未到达；已直接开始渲染。';
        renderFixture(currentTheme);
      }
    } else {
      statusEl.textContent = 'preview.js 未能加载，示例无法渲染。';
    }
  });

  updateThemeButtons();
  refreshControls();
})();
