/* ==========================================================================
   PDFMathTranslate-next · Web UI 前端
   - ui 组件层：Toast 提示 / 对话框（替代原生 alert、confirm，保持桌面应用观感）
   - 页面切换与侧边栏高亮
   - 后端 REST API 对接：设置读写、文件上传、任务提交/进度/下载、术语表
   ========================================================================== */

(function () {
  "use strict";

  var DEFAULT_PAGE = "home";
  var POLL_INTERVAL = 1500;
  var csrf = document.querySelector('meta[name="pdf2zh-csrf"]');
  var RUST_WEB = !!csrf;
  var locale = window.pdfmathLocale;
  var tr = locale ? locale.text : function (text) { return text; };
  var fmt = locale ? locale.format : function (key) {
    var values = arguments;
    return key.replace(/\{(\d+)\}/g, function (_, index) { return values[Number(index) + 1]; });
  };
  var SHARED = !!document.querySelector('meta[name="pdf2zh-shared"]');
  var PDF_KINDS = ["dual", "mono", "dual_no_watermark", "mono_no_watermark"];
  var pendingRequests = new Map();

  /* ------------------------------------------------------------ DOM 工具 */
  function $(id) { return document.getElementById(id); }
  function setText(el, text) { if (el) el.textContent = text == null ? "" : String(text); }
  function show(el, visible) { if (el) el.style.display = visible ? "" : "none"; }
  function esc(text) {
    return String(text == null ? "" : text).replace(/[&<>"']/g, function (ch) {
      return { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[ch];
    });
  }
  function icon(id, cls) {
    return '<svg class="icon' + (cls ? " " + cls : "") + '"><use href="#' + id + '"/></svg>';
  }

  /* ============================================================ ui 组件层 */
  var ui = (function () {
    var stack = null;

    function stackNode() {
      if (!stack) {
        stack = document.createElement("div");
        stack.className = "toast-stack";
        document.body.appendChild(stack);
      }
      return stack;
    }

    var ICONS = {
      success: "i-circle-check",
      error: "i-triangle-alert",
      info: "i-info",
      loading: "i-loader",
    };

    function toast(options) {
      var opts = options || {};
      var type = opts.type || "info";
      var node = document.createElement("div");
      node.className = "toast";
      if (type === "loading") node.style.position = "relative";
      node.innerHTML =
        '<span class="toast-icon ' + type + '">' + icon(ICONS[type] || ICONS.info) + "</span>" +
        '<span class="toast-texts">' +
        '  <span class="toast-title">' + esc(tr(opts.title || "")) + "</span>" +
        (opts.desc ? '<span class="toast-desc">' + esc(tr(opts.desc)) + "</span>" : "") +
        "</span>" +
        '<button class="toast-close" title="' + esc(tr("关闭提示")) + '">' + icon("i-x") + "</button>" +
        (type === "loading" ? '<span class="toast-progress"></span>' : "");
      stackNode().appendChild(node);

      var closed = false;
      function close() {
        if (closed) return;
        closed = true;
        node.classList.add("leaving");
        setTimeout(function () { if (node.parentNode) node.parentNode.removeChild(node); }, 180);
      }

      node.querySelector(".toast-close").addEventListener("click", close);
      var timer = null;
      if (type !== "loading" && opts.duration !== 0) {
        timer = setTimeout(close, opts.duration || 3200);
      }

      return {
        close: function () { if (timer) clearTimeout(timer); close(); },
        update: function (title, desc) {
          setText(node.querySelector(".toast-title"), tr(title));
          var descNode = node.querySelector(".toast-desc");
          if (descNode) setText(descNode, tr(desc));
        },
      };
    }

    /**
     * 对话框。options: { title, desc, confirmText, cancelText, destructive, narrow, loading }
     * 返回 Promise<boolean>（确认 true / 取消 false）
     */
    function dialog(options) {
      var opts = options || {};
      return new Promise(function (resolve) {
        var overlay = document.createElement("div");
        overlay.className = "overlay";
        var cancelHtml = opts.cancelText === null
          ? ""
          : '<button class="btn btn-outline" data-role="cancel">' + esc(tr(opts.cancelText || "取消")) + "</button>";
        var iconHtml = opts.loading
          ? '<span class="dialog-icon-wrap"><span class="spinner"></span></span>'
          : "";
        overlay.innerHTML =
          '<div class="dialog' + (opts.narrow || opts.loading ? " narrow" : "") + '" role="dialog" aria-modal="true">' +
          iconHtml +
          (opts.title ? '<h2 class="dialog-title">' + esc(tr(opts.title)) + "</h2>" : "") +
          (opts.desc ? '<p class="dialog-desc">' + esc(tr(opts.desc)) + "</p>" : "") +
          '<div class="dialog-actions">' + cancelHtml +
          '<button class="btn ' + (opts.destructive ? "btn-destructive" : "btn-primary") + '" data-role="confirm">' +
          esc(tr(opts.confirmText || "确定")) + "</button>" +
          "</div></div>";

        function finish(result) {
          document.removeEventListener("keydown", onKey, true);
          if (overlay.parentNode) overlay.parentNode.removeChild(overlay);
          resolve(result);
        }

        function onKey(event) {
          if (event.key === "Escape") { event.preventDefault(); finish(false); }
          else if (event.key === "Enter") {
            event.preventDefault();
            finish(!opts.cancelFirst || document.activeElement === confirmBtn);
          }
        }

        overlay.addEventListener("click", function (event) {
          if (event.target === overlay && opts.dismissable !== false) finish(false);
        });
        var confirmBtn = overlay.querySelector('[data-role="confirm"]');
        confirmBtn.addEventListener("click", function () { finish(true); });
        var cancelBtn = overlay.querySelector('[data-role="cancel"]');
        if (cancelBtn) cancelBtn.addEventListener("click", function () { finish(false); });

        document.addEventListener("keydown", onKey, true);
        document.body.appendChild(overlay);
        (opts.cancelFirst && cancelBtn ? cancelBtn : confirmBtn).focus();
      });
    }

    return {
      toast: toast,
      dialog: dialog,
      success: function (title, desc) { return toast({ type: "success", title: title, desc: desc }); },
      error: function (title, desc) { return toast({ type: "error", title: title, desc: desc, duration: 5200 }); },
      info: function (title, desc) { return toast({ type: "info", title: title, desc: desc }); },
      loading: function (title, desc) { return toast({ type: "loading", title: title, desc: desc, duration: 0 }); },
      alert: function (title, desc) {
        return dialog({ title: title, desc: desc, confirmText: "知道了", cancelText: null, narrow: true });
      },
      confirm: function (options) {
        var opts = options || {};
        return dialog({
          title: opts.title,
          desc: opts.desc,
          confirmText: opts.confirmText || "确定",
          cancelText: opts.cancelText || "取消",
          cancelFirst: !!opts.cancelFirst,
          destructive: !!opts.destructive,
        });
      },
    };
  })();

  /* ------------------------------------------------------------------ API */
  function api(path, options) {
    options = options || {};
    if (csrf && options.method && options.method !== "GET") {
      options.headers = Object.assign({}, options.headers, { "X-PDF2ZH-CSRF": csrf.content });
    }
    return fetch(path, options).then(function (res) {
      var type = res.headers.get("content-type") || "";
      var parse = type.indexOf("application/json") >= 0 ? res.json() : res.text();
      return parse.then(function (body) {
        if (!res.ok) {
          var detail = body && body.detail ? body.detail : res.status + " " + res.statusText;
          var error = new Error(detail);
          error.status = res.status;
          throw error;
        }
        return body;
      });
    });
  }
  // Keep a one-way fingerprint and a random id in the current tab only. No
  // PDF name, prompt, key, or file path is written to browser storage.
  async function submissionKey(path, body, lookupOnly) {
    var bytes = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(path + "\n" + body));
    var fingerprint = "pdf2zh.pending." + Array.from(new Uint8Array(bytes), function (b) {
      return b.toString(16).padStart(2, "0");
    }).join("");
    var record = pendingRequests.get(fingerprint);
    if (!record) {
      try { record = JSON.parse(sessionStorage.getItem(fingerprint)); } catch (_) {}
    }
    var fresh = !record || !/^[a-f0-9-]{36}$/i.test(record.key) || !(record.expires > Date.now());
    if (lookupOnly) return fresh ? null : record;
    if (fresh) {
      record = { key: crypto.randomUUID(), expires: Date.now() + 24 * 3600000 };
    }
    pendingRequests.set(fingerprint, record);
    try { sessionStorage.setItem(fingerprint, JSON.stringify(record)); } catch (_) {}
    return { fingerprint: fingerprint, key: record.key, fresh: fresh };
  }
  function forgetSubmission(identity) {
    if (!identity) return;
    pendingRequests.delete(identity.fingerprint);
    try { sessionStorage.removeItem(identity.fingerprint); } catch (_) {}
  }
  async function postJson(path, payload, folderBatch, settingsTag) {
    var headers = { "Content-Type": "application/json" };
    var body = JSON.stringify(payload || {});
    var identity = null;
    if (RUST_WEB && (path === "/api/tasks" || path.endsWith("/retry"))) {
      // Retain the key after a lost response. A second click must not start
      // another billable job until the first response is known.
      identity = await submissionKey(path, body);
      headers["Idempotency-Key"] = identity.key;
      if (settingsTag) headers["If-Match"] = settingsTag;
    }
    return api(path, { method: "POST", headers: headers, body: body }).then(function (result) {
      forgetSubmission(identity);
      if (folderBatch && identity && identity.fresh && result && result.id &&
          (result.status === "queued" || result.status === "running")) {
        folderBatch(result.id);
      }
      return result;
    }, function (error) {
      if (error.status && error.status < 500) forgetSubmission(identity);
      throw error;
    });
  }
  function putJson(path, payload) {
    var headers = { "Content-Type": "application/json" };
    if (path === "/api/settings" && state.settings && state.settings.settings_etag) {
      headers["If-Match"] = state.settings.settings_etag;
    }
    return api(path, { method: "PUT", headers: headers, body: JSON.stringify(payload || {}) });
  }

  /* ---------------------------------------------------------------- 状态 */
  var state = {
    files: [],
    file: null,
    task: null,
    pollTimer: null,
    polling: false,
    settings: null,
    submitting: false,
    savingSettings: false,
    savedDefaults: null,
    uploading: false,
    assetsReady: !RUST_WEB,
    prefs: {},
    preview: { source: null, page: 1, pages: 1 },
  };

  /* ------------------------------------------------------------- 格式化 */
  function fmtSize(bytes) {
    if (!bytes) return "";
    if (bytes < 1024) return bytes + " B";
    if (bytes < 1048576) return (bytes / 1024).toFixed(0) + " KB";
    return (bytes / 1048576).toFixed(1) + " MB";
  }
  function fmtDuration(seconds) {
    if (seconds == null) return "";
    if (locale && locale.code() !== "zh-CN") {
      return (seconds >= 60 ? Math.floor(seconds / 60) + " min " : "") + Math.round(seconds % 60) + " s";
    }
    if (seconds < 60) return Math.round(seconds) + " 秒";
    return Math.floor(seconds / 60) + " 分 " + Math.round(seconds % 60) + " 秒";
  }
  function fmtTime(ts) {
    if (!ts) return "";
    var date = new Date(ts * 1000);
    if (locale && locale.code() !== "zh-CN") {
      return date.toLocaleString(locale.code(), { dateStyle: "short", timeStyle: "short" });
    }
    var now = new Date();
    var hhmm = ("0" + date.getHours()).slice(-2) + ":" + ("0" + date.getMinutes()).slice(-2);
    if (date.toDateString() === now.toDateString()) return "今天 " + hhmm;
    var yesterday = new Date(now.getTime() - 86400000);
    if (date.toDateString() === yesterday.toDateString()) return "昨天 " + hhmm;
    return (date.getMonth() + 1) + "-" + date.getDate() + " " + hhmm;
  }

  function statusLabel(status) {
    return tr({ running: "翻译中", queued: "排队中", done: "已完成", failed: "失败", cancelled: "已取消" }[status] || status);
  }
  function statusDotClass(status) {
    if (status === "running") return "running";
    if (status === "done") return "done";
    if (status === "failed") return "failed";
    return "queued";
  }
  /** 页数 / 页范围统一展示，避免把 "1-5" 当成页数 */
  function pagesLabel(task) {
    if (task.pages) return tr("页面范围") + " " + task.pages;
    if (task.page_count) return fmt("{0} 页", task.page_count);
    return "";
  }
  function taskMetrics(task) {
    var parts = [];
    if (task.total_seconds != null) parts.push(fmt("引擎耗时 {0}", fmtDuration(task.total_seconds)));
    if (task.peak_rss_bytes > 0) {
      var peak = Math.ceil(task.peak_rss_bytes / 1048576);
      parts.push(fmt("翻译进程峰值 {0} MiB", peak));
    }
    if (task.layout_cache_hits > 0) parts.push(fmt("版面缓存命中 {0} 次", task.layout_cache_hits));
    var usage = task.token_usage || {};
    if (usage.main && usage.main.total > 0) parts.push(fmt("正文 {0} tokens", usage.main.total));
    if (usage.term && usage.term.total > 0) parts.push(fmt("提词 {0} tokens", usage.term.total));
    if (task.glossary_reused) parts.push(tr("已复用论文术语表"));
    return parts.join(" · ");
  }
  function taskWarnings(task) {
    var parts = [];
    if (task.skipped_scans) parts.push(fmt("已跳过 {0} 个扫描页。请开启 OCR 后重试。", task.skipped_scans));
    if (task.extraction_complete === false) parts.push(tr("部分术语未能提取。请核对译文和术语表。"));
    if (task.unplaced_lines) parts.push(fmt("有 {0} 行译文未能排入原版面，请核对输出。", task.unplaced_lines));
    return parts.join(" ");
  }
  function taskStatusText(task) {
    if (task.status === "done") {
      var duration = task.total_seconds == null && task.duration != null ? fmtDuration(task.duration) : "";
      var parts = [pagesLabel(task), duration].filter(Boolean);
      return tr("已完成") + (parts.length ? " · " + parts.join(" · ") : "");
    }
    if (task.status === "failed") return tr("失败") + " · " + tr(task.error || "未知错误");
    if (task.status === "cancelled") return tr("已取消");
    return tr(task.message || statusLabel(task.status)) + " · " + Math.round(task.progress || 0) + "%";
  }

  /* ------------------------------------------------------------ 页面切换 */
  var navItems = Array.prototype.slice.call(document.querySelectorAll(".nav-item[data-page]"));
  var pages = Array.prototype.slice.call(document.querySelectorAll(".page"));

  function showPage(pageId) {
    var target = pages.some(function (p) { return p.id === "page-" + pageId; }) ? pageId : DEFAULT_PAGE;
    if (SHARED && target === "settings") target = DEFAULT_PAGE;
    var main = document.querySelector(".main");
    if (!$("page-" + target).classList.contains("active")) main.scrollTop = 0;
    pages.forEach(function (page) { page.classList.toggle("active", page.id === "page-" + target); });
    navItems.forEach(function (item) { item.classList.toggle("active", item.dataset.page === target); });
    syncPreview();
    if (window.history && window.history.replaceState) {
      window.history.replaceState(null, "", "#" + target);
    }
  }
  navItems.forEach(function (item) {
    item.addEventListener("click", function () {
      showPage(item.dataset.page);
      if (RUST_WEB && ["queue", "outputs"].includes(item.dataset.page)) synchronizeHistory();
    });
  });

  /* ------------------------------------------------------------ 开关辅助 */
  function switchRowInput(labelPrefix) {
    var rows = Array.prototype.slice.call(document.querySelectorAll(".switch-row"));
    for (var i = 0; i < rows.length; i++) {
      var label = rows[i].querySelector(".switch-label");
      if (label && (label.dataset.setting || label.textContent.trim()).indexOf(labelPrefix) === 0) {
        return rows[i].querySelector('input[type="checkbox"]');
      }
    }
    return null;
  }
  function switchChecked(labelPrefix, fallback) {
    var input = switchRowInput(labelPrefix);
    return input ? input.checked : !!fallback;
  }

  /* --------------------------------------------------------------- 下载 */
  var directoryRequest = null;

  function desktopBridgeAvailable() {
    return !RUST_WEB && !!(window.chrome && window.chrome.webview && window.chrome.webview.postMessage);
  }

  function renderDownloadDirectory(path) {
    var input = $("download-directory");
    if (input) input.value = path || "";
  }

  function chooseDownloadDirectory() {
    if (!desktopBridgeAvailable()) {
      ui.alert("仅桌面版支持选择目录", "浏览器模式会使用浏览器自身的默认下载目录。");
      return Promise.resolve(null);
    }
    if (directoryRequest) return directoryRequest.promise;

    var resolveRequest;
    var promise = new Promise(function (resolve) { resolveRequest = resolve; });
    directoryRequest = { promise: promise, resolve: resolveRequest };
    window.chrome.webview.postMessage(JSON.stringify({ type: "choose-download-directory" }));
    return promise;
  }

  function ensureDownloadDirectory() {
    // 普通浏览器不能由网页指定文件系统目录，交给浏览器自身的下载设置。
    if (!desktopBridgeAvailable()) return Promise.resolve(true);
    if (state.prefs.download_directory) return Promise.resolve(true);
    return chooseDownloadDirectory().then(function (path) {
      if (!path) return false;
      state.prefs.download_directory = path;
      renderDownloadDirectory(path);
      return savePrefs({ download_directory: path }).then(function () { return true; });
    });
  }

  function performDownload(url) {
    var link = document.createElement("a");
    link.href = url;
    link.download = "";
    document.body.appendChild(link);
    link.click();
    document.body.removeChild(link);
  }

  function triggerDownload(url) {
    return ensureDownloadDirectory().then(function (ready) {
      if (!ready) {
        ui.info("已取消下载", "选择并保存默认下载目录后即可下载。");
        return false;
      }
      performDownload(url);
      return true;
    });
  }

  function taskDownloadUrl(task, kind) {
    return "/api/tasks/" + task.id + "/download?kind=" + encodeURIComponent(kind) +
      "&source=" + encodeURIComponent(task.filename || "document.pdf");
  }

  if (desktopBridgeAvailable()) {
    window.chrome.webview.addEventListener("message", function (event) {
      var message = event.data || {};
      if (message.type !== "download-directory-selected") return;
      var request = directoryRequest;
      directoryRequest = null;
      if (message.path) {
        state.prefs.download_directory = message.path;
        renderDownloadDirectory(message.path);
      }
      if (request) request.resolve(message.path || null);
    });
  }

  /* --------------------------------------------------------------- 首页 */
  function updateSubmitButton() {
    var busy = state.uploading || state.submitting;
    var unavailable = busy || state.savingSettings || !state.assetsReady || !state.settings;
    $("translate-btn").disabled = unavailable;
    var remaining = state.files.filter(function (file) { return !file.taskId; }).length;
    show($("translate-all"), state.files.length > 1 && remaining > 0);
    setText($("translate-all"), fmt("批量翻译未提交的 {0} 份文件", remaining));
    $("translate-all").disabled = unavailable;
    $("file-remove").disabled = busy;
    $("url-add").disabled = busy;
    $("url-native").disabled = busy;
    $("url-pdf").disabled = busy;
    $("file-select").disabled = busy;
  }

  function assetMessage(assets) {
    var pending = assets.state === "verifying" || assets.state === "downloading";
    if (SHARED && !pending && assets.state !== "ready") {
      return tr("请联系主持人，在本机准备排版资源后重新共享。");
    }
    var details = tr(assets.message);
    if (assets.phase === "missing" && assets.missing_count) {
      details = fmt("缺少或损坏 {0} 项资源，请点击「准备 / 重试资源」。", assets.missing_count);
    } else if (assets.state === "downloading" && assets.message.startsWith("正在准备 ")) {
      details = tr("准备资源") + " · " + assets.message.slice("正在准备 ".length);
    } else if (assets.state === "ready" && assets.message.startsWith("普通 PDF 可翻译。OCR ")) {
      details = tr("普通 PDF 可翻译。") + " OCR · " + tr(assets.message.slice("普通 PDF 可翻译。OCR ".length));
    }
    if (pending && assets.total_bytes && assets.completed_bytes) {
      details += " · " + fmtSize(assets.completed_bytes) + " / " + fmtSize(assets.total_bytes);
    }
    return details;
  }

  function initAssets() {
    if (!RUST_WEB) return;
    var timer = null;
    function request(command) {
      clearTimeout(timer);
      var busy = command !== "status";
      ["prepare", "prepare-ocr", "cancel"].forEach(function (action) {
        $("assets-" + (action === "prepare-ocr" ? "ocr" : action)).disabled = busy;
      });
      var path = "/api/assets/" + command;
      (busy ? postJson(path) : api(path)).then(function (assets) {
        var ready = assets.state === "ready";
        var pending = assets.state === "verifying" || assets.state === "downloading";
        state.assets = assets;
        state.assetsReady = ready;
        updateSubmitButton();
        $("assets-panel").dataset.state = assets.state;
        setText($("assets-status"), assetMessage(assets));
        show($("assets-prepare"), !SHARED && !ready && !pending);
        show($("assets-cancel"), !SHARED && pending && (assets.state === "downloading" || assets.preparing_ocr));
        show($("assets-ocr"), !SHARED && ready && !assets.ocr_ready);
        if (pending || busy) timer = setTimeout(function () { request("status"); }, 850);
      }).catch(function (error) {
        setText($("assets-status"), tr("读取排版资源失败") + " · " + tr(error.message));
        timer = setTimeout(function () { request("status"); }, 5000);
      });
    }
    show($("assets-panel"), true);
    $("assets-prepare").addEventListener("click", function () { request("prepare"); });
    $("assets-ocr").addEventListener("click", function () { request("prepare-ocr"); });
    $("assets-cancel").addEventListener("click", function () { request("cancel"); });
    request("status");
  }

  function inputsValid(inSettings) {
    if (!RUST_WEB) return true;
    var split = document.querySelector('[data-pdf-option="split_short_lines"]');
    document.querySelector('[data-pdf-value="short_line_split_factor"]').min = split.checked ? "0.1" : "0";
    var candidates = "[data-pdf-value]" + (inSettings ? ",#qps,#workers,#rpc-doclayout,[data-provider-key]" : "");
    var invalid = Array.from(document.querySelectorAll(candidates)).find(function (input) {
      return !input.disabled && !input.checkValidity();
    });
    if (!invalid) return true;
    showPage(invalid.closest("#page-settings") ? "settings" : "home");
    var parent = invalid.closest("details");
    if (parent) parent.open = true;
    invalid.scrollIntoView({ block: "center" });
    invalid.reportValidity();
    return false;
  }

  function appendLayoutOptions(payload) {
    if (!RUST_WEB) return;
    document.querySelectorAll("[data-pdf-option]").forEach(function (input) {
      payload[input.dataset.pdfOption] = input.checked;
    });
    document.querySelectorAll("[data-pdf-value]").forEach(function (input) {
      var value = input.value.trim();
      payload[input.dataset.pdfValue] = !value ? null : (input.type === "number" ? Number(value) : value);
    });
    var terms = rateValues("term-");
    payload.term_qps = terms.qps;
    payload.term_pool_max_workers = terms.pool;
  }

  function setupLanguages() {
    var codes = "en zh-CN zh-HK zh-TW ja ko pl ru es pt pt-BR fr ms id tk tl vi kk de nl ga it el sv da no is fi uk cs ro hu sk hr et lv lt be mk sq sr sl ca bg mt sw am om ti ht la lo ml gu th my ta te or hy mn ka km bs lb rm tr si uz ky tg ab aa af ak an av ee ay oj oc os pi ba eu br ch ce cv tn nr ng fo fj fy lg kg kl cu gn ia hz ki rn rw gl kr kw kv xh co cr qu ku kj li ln gv mg mh mi nv na ny nn sc se sm sg sn eo gd so st tt ty to tw wa cy ve vo ie ho ig io iu ik ii yo za ts zu ar he fa hi bn ur ne ps".split(" ");
    var names = typeof Intl.DisplayNames === "function" ?
      new Intl.DisplayNames([locale ? locale.code() : "zh-CN"], { type: "language" }) : null;
    ["langfrom", "langto"].forEach(function (id) {
      var select = $(id);
      if (names && locale) {
        Array.from(select.options).forEach(function (option) {
          if (option.value === "auto") { option.text = tr("自动检测"); return; }
          try {
            var label = names.of(option.value);
            option.text = label !== option.value ? label + " · " + option.value : option.value;
          } catch (_) { option.text = option.value; }
        });
      }
      var existing = Array.from(select.options, function (option) { return option.value; });
      codes.forEach(function (code) {
        if (existing.includes(code) || code === "auto") return;
        var label;
        try { label = names && names.of(code); } catch (_) { label = code; }
        select.add(new Option(label && label !== code ? label + " · " + code : code, code));
      });
    });
    $("swap-languages").onclick = function () {
      var source = $("langfrom").value;
      if (source === "auto") { ui.info("无法交换语言", "请先指定源语言。"); return; }
      // The Latin American Spanish variant is output-only (DeepL).
      var target = $("langto").value;
      $("langfrom").value = target === "es-419" ? "es" : target;
      $("langto").value = source;
    };
  }

  function labelFiles() {
    var select = $("file-select");
    select.replaceChildren();
    state.files.forEach(function (item, index) {
      var label = (index + 1) + ". " + item.filename + (item.taskId ? " · " + tr("已提交") : "");
      select.add(new Option(label, item.file_id, false, item === state.file));
    });
  }

  function selectFile(file) {
    state.file = file || null;
    show($("batch-files"), state.files.length > 1);
    labelFiles();
    updateSubmitButton();
    show($("preview-kind"), false);
    $("preview-kind").onchange = null;
    $("preview-kind").replaceChildren();
    if (file) {
      renderFileRow(file);
      setPreviewSource("/api/files/" + encodeURIComponent(file.file_id) + "/preview", file.pages || 1, file.file_id);
    } else {
      show($("file-row"), false);
      releasePreview();
      state.preview = { source: null, page: 1, pages: 1 };
      setText($("preview-badge"), tr("未选择文件"));
      setText($("preview-nav-status"), tr("未选择文件"));
      setText($("preview-area"), tr("PDF 预览"));
    }
  }

  async function reopenSource(id) {
    if (state.uploading || state.submitting) return;
    state.uploading = true;
    updateSubmitButton();
    try {
      var file = await api("/api/tasks/" + encodeURIComponent(id) + "/source");
      var index = state.files.findIndex(function (item) { return item.file_id === file.file_id; });
      // Loading an existing source makes it eligible for a new batch. Keep
      // its known jobs separately so an active version cannot be overlooked.
      if (index >= 0) file.relatedJobs = state.files[index].relatedJobs;
      rememberJob(file, id);
      if (index < 0) state.files.push(file);
      else state.files[index] = file;
      selectFile(file);
      showPage("home");
      ui.info("已载入原文", "请核对当前设置，再开始翻译。");
    } catch (error) {
      ui.error("导入失败", error.message);
    } finally {
      state.uploading = false;
      updateSubmitButton();
    }
  }

  function clearManualLink() {
    $("url-open").onclick = null;
    $("url-native").onclick = null;
    show($("url-manual"), false);
  }

  // A signed query is private. Retain it only in this closure and the input.
  // The native request requires a separate user gesture after a CORS failure.
  function offerManualLink(raw, url) {
    if (!RUST_WEB || SHARED || $("url-pdf").value.trim() !== raw) return;
    show($("url-local"), !url.port);
    $("url-native").onclick = function (event) {
      if (!event.isTrusted || url.port || $("url-pdf").value.trim() !== raw) return;
      var copy = new URL(url.href);
      copy.hash = "";
      uploadFiles(null, copy.href);
    };
    $("url-open").onclick = function (event) {
      if (!event.isTrusted || state.uploading || state.submitting || $("url-pdf").value.trim() !== raw) return;
      var link = document.createElement("a");
      link.target = "_blank";
      link.rel = "noopener noreferrer";
      link.referrerPolicy = "no-referrer";
      link.href = url.href;
      link.click();
    };
    show($("url-manual"), true);
  }

  // Default browser import never follows redirects or sends cookies,
  // referrers or the link itself to the controller.
  async function fromUrl() {
    var raw = $("url-pdf").value.trim();
    var url;
    try { url = new URL(raw); } catch (_) {}
    if (!url || url.protocol !== "https:" || url.username || url.password ||
        !url.hostname.includes(".") || /(^|\.)(localhost|local|internal|lan|home|onion|[0-9]+)\.?$/i.test(url.hostname)) {
      throw new Error("请输入公开的 HTTPS 文档链接。");
    }
    var controller = new AbortController();
    var timer = setTimeout(function () { controller.abort(); }, 90000);
    var limit = 100 * 1024 * 1024;
    var size = 0;
    var tooLarge = new Error("PDF 不能超过 100 MB。");
    try {
      var response = await fetch(url, { mode: "cors", credentials: "omit", referrerPolicy: "no-referrer",
        redirect: "error", signal: controller.signal });
      if (!response.ok || !response.body) throw new Error("网站未能提供文档。");
      if (Number(response.headers.get("content-length")) > limit) throw tooLarge;
      var bounded = response.body.pipeThrough(new TransformStream({
        transform: function (chunk, sink) {
          size += chunk.byteLength;
          if (size > limit) throw tooLarge;
          sink.enqueue(chunk);
        }
      }));
      var blob = await new Response(bounded).blob();
      var name = url.pathname.split("/").pop() || "document";
      try { name = decodeURIComponent(name); } catch (_) {}
      if (!/\.pdf$/i.test(name)) name += ".pdf";
      return new File([blob], name, { type: "application/pdf" });
    } catch (error) {
      if (error === tooLarge || size > limit) throw tooLarge;
      offerManualLink(raw, url);
      if (error.name === "AbortError") throw new Error("下载超时，请下载到本机后导入。");
      if (error instanceof TypeError) throw new Error("网站拒绝跨站读取或链接发生跳转，请下载到本机后导入。");
      throw new Error("网站未能提供文档。");
    } finally {
      clearTimeout(timer);
      controller.abort();
    }
  }

  function initHome() {
    var dropzone = $("dropzone");
    var picker = document.createElement("input");
    picker.type = "file";
    picker.accept = "application/pdf,.pdf";
    picker.multiple = true;
    setupLanguages();
    $("file-select").addEventListener("change", function () {
      selectFile(state.files[this.selectedIndex]);
    });
    $("translate-all").addEventListener("click", function () {
      startTranslate(state.files.filter(function (file) { return !file.taskId; }));
    });
    if (RUST_WEB && !SHARED) {
      show($("url-options"), true);
      $("url-pdf").addEventListener("input", clearManualLink);
      $("url-add").addEventListener("click", function () { uploadFiles(null); });
    }
    picker.style.display = "none";
    document.body.appendChild(picker);

    if (dropzone) {
      dropzone.addEventListener("click", function () { if (!state.uploading) picker.click(); });
      dropzone.addEventListener("keydown", function (event) {
        if (event.key === "Enter" || event.key === " ") { event.preventDefault(); dropzone.click(); }
      });
      ["dragenter", "dragover"].forEach(function (name) {
        dropzone.addEventListener(name, function (event) {
          event.preventDefault();
          dropzone.style.borderColor = "var(--primary)";
        });
      });
      ["dragleave", "drop"].forEach(function (name) {
        dropzone.addEventListener(name, function (event) {
          event.preventDefault();
          dropzone.style.borderColor = "";
        });
      });
      dropzone.addEventListener("drop", function (event) {
        if (event.dataTransfer && event.dataTransfer.files.length) uploadFiles(Array.from(event.dataTransfer.files));
      });
    }

    picker.addEventListener("change", function () {
      if (picker.files && picker.files.length) uploadFiles(Array.from(picker.files));
      picker.value = "";
    });

    var translateBtn = $("translate-btn");
    if (translateBtn) translateBtn.addEventListener("click", function () {
      startTranslate(state.file ? [state.file] : []);
    });
    var cancelBtn = $("cancel-btn");
    if (cancelBtn) cancelBtn.addEventListener("click", cancelTask);
    var dual = $("dl-dual");
    if (dual) dual.addEventListener("click", function () { downloadOutput("dual"); });
    var mono = $("dl-mono");
    if (mono) mono.addEventListener("click", function () { downloadOutput("mono"); });
    var historyBtn = $("home-history-btn");
    if (historyBtn) historyBtn.addEventListener("click", function () { showPage("queue"); });

    var promoUse = $("promo-use");
    if (promoUse) promoUse.addEventListener("click", function () {
      var service = $("svc");
      if (service) {
        var option = Array.prototype.slice.call(service.options).filter(function (item) {
          return /SiliconFlow/i.test(item.value) || /SiliconFlow/i.test(item.textContent);
        })[0];
        if (option) {
          service.value = option.value;
          syncService();
        }
      }
      showPage("settings");
      ui.info("已选择 SiliconFlow", "请在设置页确认并保存翻译服务。");
    });

    initPreviewNav();

    var removeFile = $("file-remove");
    if (removeFile) {
      removeFile.addEventListener("click", function () {
        var index = state.files.indexOf(state.file);
        if (index >= 0) state.files.splice(index, 1);
        selectFile(state.files[Math.min(index, state.files.length - 1)]);
        ui.info("已移除文件", "可以重新选择一份 PDF");
      });
    }

    // 页码范围：仅「自定义页码」时显示输入框
    var rangeSelect = $("pagerange");
    var customField = $("customrange") ? $("customrange").closest(".field") : null;
    function syncRangeField() {
      if (!customField || !rangeSelect) return;
      var custom = rangeSelect.value.indexOf("自定义") === 0;
      show(customField, custom);
    }
    if (rangeSelect) {
      rangeSelect.addEventListener("change", syncRangeField);
      syncRangeField();
    }

    show($("dl-dual"), false);
    show($("dl-mono"), false);
  }

  async function uploadFiles(files, nativeUrl) {
    if (state.uploading || state.submitting) return;
    var original = $("url-pdf").value.trim();
    clearManualLink();
    state.uploading = true;
    updateSubmitButton();
    var pending = ui.loading("正在导入文档", files ? "逐一读取 PDF…" : "正在下载 PDF…");
    var added = [];
    var errors = [];
    try {
      if (nativeUrl && RUST_WEB && !SHARED) {
        var imported = await postJson("/api/files/from-url", { url: nativeUrl });
        added.push(imported);
        state.files.push(imported);
        $("url-pdf").value = "";
        files = [];
      } else if (!files) {
        files = [await fromUrl()];
        $("url-pdf").value = "";
      }
      // Keep a single multipart upload alive, even for a large selection.
      for (var i = 0; i < files.length; i++) {
        var file = files[i];
        pending.update(tr("导入") + " " + (i + 1) + " / " + files.length, file.name);
        try {
          if (!/\.pdf$/i.test(file.name)) throw new Error("仅支持 PDF 文件");
          if (file.size > 100 * 1024 * 1024) throw new Error("PDF 不能超过 100 MB。");
          var form = new FormData();
          form.append("file", file);
          var result = await api("/api/files", { method: "POST", body: form });
          added.push(result);
          state.files.push(result);
        } catch (error) {
          errors.push(file.name + " · " + tr(error.message));
        }
      }
      if (added.length) {
        selectFile(added[0]);
        ui.success("文件已就绪", added.length === 1 ? added[0].filename : fmt("已导入 {0} 份文件", added.length));
      }
      if (errors.length) ui.error(tr("导入失败") + " · " + errors.length, errors.slice(0, 3).join(" · "));
    } catch (error) {
      if (nativeUrl) offerManualLink(original, new URL(original));
      ui.error("导入失败", error.message);
    } finally {
      pending.close();
      state.uploading = false;
      updateSubmitButton();
    }
  }

  function renderFileRow(info) {
    var row = $("file-row");
    if (!row) return;
    var meta = row.querySelector(".file-meta");
    if (meta) {
      setText(meta.querySelector(".file-name"), info.filename);
      var bits = [];
      if (info.pages) bits.push(fmt("{0} 页", info.pages));
      if (info.size) bits.push(fmtSize(info.size));
      setText(meta.querySelector(".file-info"), bits.join(" · ") || "已上传");
    }
    setText(row.querySelector(".chip"), tr(info.taskId ? "已提交" : "已就绪"));
    show(row, true);
  }

  function resolvePages(file) {
    var value = $("pagerange").value;
    if (value === "仅第一页") return "1";
    if (value.indexOf("前 5") === 0) return "1-" + Math.min(5, file.pages || 5);
    if (value.indexOf("自定义") === 0) return $("customrange").value.trim();
    return "";
  }

  // Never infer document identity from a name, page count or size. This
  // per-tab association follows only accepted jobs and verified source IDs.
  function rememberJob(file, id) {
    if (!file || !id) return;
    if (!file.relatedJobs) file.relatedJobs = new Set();
    file.relatedJobs.add(id);
  }

  async function confirmActiveJobs(jobs, path) {
    if (!RUST_WEB) return true;
    var known = jobs.filter(function (job) { return job.file.relatedJobs; });
    if (!known.length) return true;
    // Read the live queue, not a possibly stale, paged UI snapshot. The
    // service returns every active job regardless of the history limit.
    var page = await api("/api/history?limit=1");
    if (!page || !Array.isArray(page.active)) throw new Error("读取历史失败");
    var active = new Set();
    page.active.forEach(function (task) {
      if (task.status !== "queued" && task.status !== "running") return;
      active.add(task.id);
      if (task.parent_task_id) active.add(task.parent_task_id);
    });
    var count = 0;
    for (var job of known) {
      if (!Array.from(job.file.relatedJobs).some(function (id) { return active.has(id); })) continue;
      // A replay after losing the response already has a pending key.
      // Inspect it without reserving a new key before the user agrees.
      if (!await submissionKey(path, JSON.stringify(job.payload), true)) count++;
    }
    if (!count) return true;
    return ui.confirm({
      title: "再次提交翻译？",
      desc: fmt("有 {0} 份原文已在排队或翻译中。继续会创建新任务，可能重复计费。", count),
      confirmText: "继续提交",
      cancelFirst: true,
    });
  }

  async function startTranslate(files) {
    if (state.submitting || state.uploading || state.savingSettings || !state.assetsReady || !state.settings) return;
    if (!files.length) { ui.alert("还没有选择文件", "请先导入一份 PDF 文档。"); return; }
    if (reviewDraft()) return;
    if (!inputsValid(false)) return;
    var options = {
      lang_in: $("langfrom").value,
      lang_out: $("langto").value,
      no_dual: !switchChecked("双语对照输出", true),
      no_mono: !switchChecked("单语纯净输出", true),
      watermark_output_mode: $("watermark-mode").value,
      auto_term_extraction: switchChecked("自动术语提取", false),
    };
    appendLayoutOptions(options);
    if ($("pagerange").value.indexOf("自定义") === 0 && !resolvePages(files[0])) {
      ui.alert("请填写页码", "输入页码范围，例如 1,3,5-10。");
      return;
    }
    if (options.no_dual && options.no_mono) {
      ui.alert("输出模式不能同时关闭", "双语版与单语版至少开启一项。");
      return;
    }
    // Bind every file to the same reviewed settings, including after a
    // confirmation dialog or a concurrent save from another tab.
    var settingsTag = state.settings.settings_etag;
    var jobs = files.map(function (file) {
      return { file: file, payload: Object.assign({ file_id: file.file_id, pages: resolvePages(file) }, options) };
    });
    state.submitting = true;
    updateSubmitButton();
    var accepted = [];
    var errors = [];
    var folderBatch = newFolderBatch();
    try {
      if (!await confirmActiveJobs(jobs, "/api/tasks")) return;
      for (var i = 0; i < jobs.length; i++) {
        var job = jobs[i];
        try {
          var task = await postJson("/api/tasks", job.payload, folderBatch, settingsTag);
          rememberJob(job.file, task.id);
          job.file.taskId = task.id;
          accepted.push(task);
          var option = $("file-select").options[state.files.indexOf(job.file)];
          if (option && !option.text.endsWith(" · " + tr("已提交"))) option.text += " · " + tr("已提交");
        } catch (error) {
          errors.push(job.file.filename + " · " + tr(error.message));
          if (error.status === 412) break;
        }
      }
      if (accepted.length) {
        if (state.file) renderFileRow(state.file);
        state.task = accepted[0];
        renderProgress(state.task);
        startPolling();
        ui.info("任务已加入队列", fmt("已提交 {0} 份文件，可在任务队列查看进度。", accepted.length));
      }
      if (errors.length) ui.error(tr("提交失败") + " · " + errors.length, errors.slice(0, 3).join(" · "));
    } catch (error) {
      ui.error("提交失败", error.message);
    } finally {
      state.submitting = false;
      updateSubmitButton();
    }
  }

  function startPolling() {
    if (state.pollTimer) clearInterval(state.pollTimer);
    state.pollTimer = setInterval(pollTask, POLL_INTERVAL);
    pollTask();
  }

  function stopPolling() {
    clearInterval(state.pollTimer);
    state.pollTimer = null;
    if (!state.submitting && pendingFolders) pendingFolders.clear();
  }

  function firstActiveTask(tasks, excludeId) {
    var candidates = tasks.filter(function (task) { return task.id !== excludeId; });
    return candidates.filter(function (task) { return task.status === "running"; })[0] ||
      candidates.filter(function (task) { return task.status === "queued"; })[0] ||
      null;
  }

  var historyRetry = null;
  var retryDelay = 1000;
  function synchronizeHistory() {
    clearTimeout(historyRetry);
    if (state.pollTimer || state.polling) return;
    readTasks().then(function (tasks) {
      retryDelay = 1000;
      refreshQueue(tasks);
      refreshHistory(tasks);
      refreshOutputs(tasks);
      var active = firstActiveTask(tasks);
      if (active && !state.pollTimer) {
        state.task = active;
        renderProgress(active);
        startPolling();
      }
    }).catch(function () {
      // An unavailable server on first load must not leave the queue idle.
      // Read-only retries cannot resubmit a billable translation.
      if (!RUST_WEB) return;
      setText($("task-list"), tr("正在重新连接任务队列…"));
      historyRetry = setTimeout(synchronizeHistory, retryDelay);
      retryDelay = Math.min(retryDelay * 2, 30000);
    });
  }

  function pollTask() {
    if (!state.task || state.polling) return;
    state.polling = true;
    var taskId = state.task.id;
    readTasks()
      .then(async function (tasks) {
        refreshQueue(tasks);
        var task = tasks.filter(function (item) { return item.id === taskId; })[0];
        if (!task && RUST_WEB) {
          // A history read may have started before this submission or on
          // another page. Only an actual 404 means the task disappeared.
          try { task = await api("/api/tasks/" + encodeURIComponent(taskId)); }
          catch (error) { if (error.status !== 404) throw error; }
        }
        if (!state.task || state.task.id !== taskId) return;
        if (pendingFolders && pendingFolders.size) {
          // Include the focused task fetched separately on older history pages.
          if (task) checkFolder(task);
          tasks.forEach(checkFolder);
        }
        if (!task) {
          state.task = firstActiveTask(tasks);
          if (!state.task) stopPolling();
          return;
        }
        state.task = task;
        renderProgress(task);
        if (task.status === "done" || task.status === "failed" || task.status === "cancelled") {
          refreshHistory(tasks);
          refreshOutputs(tasks);
          if (task.status === "done") {
            var previewKind = task.outputs && task.outputs.dual
              ? "dual"
              : (task.outputs && task.outputs.mono ? "mono" : null);
            // An unattended queue has no preview target. A manual selection
            // (a page, original, or output version) wins over auto-preview.
            if (previewKind && state.file && state.file.taskId === task.id &&
                state.preview.followFile === state.file.file_id) {
              previewTask(task, previewKind, state.file.file_id);
            }
            var warning = taskWarnings(task);
            if (warning) ui.info("部分内容保留原文", warning);
            else ui.success("翻译完成", "可在文档输出中预览和下载已生成的文件");
            if (!RUST_WEB && switchChecked("翻译完成后打开输出目录", false) && task.outputs) {
              revealOutput(task);
            }
          } else if (task.status === "failed") {
            ui.error("翻译失败", task.error || "未知错误");
          } else {
            ui.info("已取消", "任务已停止");
          }

          // 当前任务结束后继续跟踪同一份队列快照中的下一项，避免主页停在
          // 已完成状态，而任务队列仍有正在变化的进度。
          var nextTask = firstActiveTask(tasks, task.id);
          if (nextTask) {
            state.task = nextTask;
            renderProgress(nextTask);
          } else if (state.pollTimer) {
            stopPolling();
          }
        }
      })
      .catch(function () { /* 轮询失败静默重试 */ })
      .then(function () { state.polling = false; });
  }

  function renderProgress(task) {
    var progressLabel = statusLabel(task.status);
    setText($("progress-desc"), (task.filename ? task.filename + " · " : "") + progressLabel);
    var message = RUST_WEB && task.status === "done" ? "译文已生成，可在文档输出中下载" : task.message;
    setText($("progress-status"), tr(message || statusLabel(task.status)));
    setText($("progress-metrics"), taskMetrics(task));
    setText($("progress-warning"), taskWarnings(task));
    var percent = Math.round(task.progress || 0);
    setText($("progress-percent"), percent + "%");
    var fill = $("progress-fill");
    if (fill) fill.style.width = percent + "%";
    var outputs = task.outputs || {};
    show($("dl-dual"), task.status === "done" && !!outputs.dual);
    show($("dl-mono"), task.status === "done" && !!outputs.mono);
  }

  function cancelTask() {
    if (!state.task) { ui.alert("没有进行中的任务", "请先提交一次翻译。"); return; }
    if (state.task.status !== "running" && state.task.status !== "queued") {
      ui.alert("任务已结束", statusLabel(state.task.status));
      return;
    }
    // The current job can finish while the dialog is open. A later job in
    // the queue must never inherit a cancellation intended for this one.
    var target = state.task;
    ui.confirm({
      title: "取消当前翻译？",
      desc: target.filename + " · " + tr("已完成的页面不会保留，稍后需要重新开始。"),
      confirmText: "取消任务",
      cancelText: "继续翻译",
      destructive: true,
    }).then(function (ok) {
      if (!ok) return;
      postJson("/api/tasks/" + encodeURIComponent(target.id) + "/cancel", {})
        .then(function (task) {
          if (state.task && state.task.id === task.id) { state.task = task; renderProgress(task); }
        })
        .catch(function (error) { ui.error("取消失败", error.message); });
    });
  }

  function downloadOutput(kind) {
    if (!state.task || !state.task.outputs || !state.task.outputs[kind]) {
      ui.alert("暂无可下载文件", "翻译完成后才能下载。");
      return;
    }
    triggerDownload(taskDownloadUrl(state.task, kind));
  }

  function revealOutput(task, kind) {
    if (RUST_WEB) {
      kind = kind || (task.outputs.dual ? "dual" : "mono");
      previewTask(task, kind);
      showPage("home");
      $("preview-area").scrollIntoView({ block: "center" });
      return;
    }
    var path = task.outputs && (task.outputs.dual || task.outputs.mono);
    if (!path) return;
    postJson("/api/reveal", { path: path }).catch(function () { /* 忽略 */ });
  }

  // This map belongs to one live, opted-in tab only. Never rebuild it from
  // preferences, history or retries of a request whose response was lost.
  var pendingFolders = null;
  function newFolderBatch() {
    if (!pendingFolders) return null;
    var owner = pendingFolders;
    var ids = new Set();
    function consume() {
      ids.forEach(function (key) { owner.delete(key); });
      ids = null;
    }
    return function (id) {
      // Disabling the option also revokes in-flight submissions. A batch
      // can finish its first document while later documents are queued.
      if (owner !== pendingFolders || !ids) return;
      ids.add(id);
      owner.set(id, consume);
    };
  }

  function checkFolder(task) {
    var consume = pendingFolders.get(task.id);
    if (!consume || task.status === "queued" || task.status === "running") return;
    pendingFolders.delete(task.id);
    if (task.status !== "done" || !task.outputs) return;
    var kind = PDF_KINDS.find(function (k) { return task.outputs[k]; });
    if (!kind) return;
    // Consume before issuing the request, even if its response is lost.
    consume();
    locateOutput(task.id, kind);
  }

  function locateOutput(id, kind) {
    if (!RUST_WEB || SHARED) return Promise.resolve();
    return postJson("/api/reveal", { task_id: id, kind: kind })
      .catch(function (error) {
        ui.error("无法打开文件位置", tr(error.message) + " · " + tr("可在文档输出中预览和下载已生成的文件"));
      });
  }

  function locateButton(task, kind) {
    if (!RUST_WEB || SHARED) return "";
    var label = esc(tr("打开文件位置"));
    return '<button class="icon-btn outline" title="' + label + '" aria-label="' + label +
      '" data-locate-task="' + esc(task.id) + '" data-locate-kind="' + kind + '">' +
      icon("i-folder-open") + "</button>";
  }

  /* --------------------------------------------------------- PDF 预览 */
  function previewLabels() {
    return { source: tr("原文"), mono: tr("单语版"), dual: tr("双语版"),
      mono_no_watermark: tr("单语版") + " · " + tr("无水印"), dual_no_watermark: tr("双语版") + " · " + tr("无水印") };
  }

  function previewTask(task, kind, followFile) {
    var label = previewLabels();
    var choices = PDF_KINDS.filter(function (k) { return task.outputs[k]; });
    if (RUST_WEB && task.has_source !== false) choices.unshift("source");
    var select = $("preview-kind");
    select.replaceChildren();
    choices.forEach(function (key) { select.add(new Option(label[key], key, false, key === kind)); });
    show(select, choices.length > 1);
    function version(automatic) {
      var suffix = select.value === "source" ? "/source-preview" : "/preview?kind=" + encodeURIComponent(select.value);
      setPreviewSource("/api/tasks/" + encodeURIComponent(task.id) + suffix, task.page_count, automatic);
    }
    select.onchange = function () { version(); };
    version(followFile);
  }

  function releasePreview() {
    var preview = state.preview;
    if (preview.controller) preview.controller.abort();
    preview.controller = null;
    if (preview.blob) URL.revokeObjectURL(preview.blob);
    preview.blob = null;
    var area = $("preview-area");
    if (preview.source) area.replaceChildren();
    area.removeAttribute("aria-busy");
  }

  function previewVisible() {
    return !document.hidden && $("page-home").classList.contains("active");
  }

  // Keep a small selection while hidden, without holding an image or a
  // pending renderer. Restoring the same page does not change the selection.
  function syncPreview() {
    var preview = state.preview;
    if (!preview.source) return;
    if (!previewVisible()) releasePreview();
    else if (!preview.controller && !preview.blob) loadPreview(preview.page);
  }

  function setPreviewSource(source, fallbackPages, followFile) {
    releasePreview();
    state.preview = { source: source, page: 1, pages: fallbackPages || 1, followFile: followFile };
    $("preview-prev").disabled = $("preview-next").disabled = true;
    syncPreview();
  }

  function loadPreview(page, manual) {
    var preview = state.preview;
    var area = $("preview-area");
    if (!area || !preview.source || !previewVisible()) return;
    if (manual) preview.followFile = null;
    if (preview.controller) preview.controller.abort();
    var controller = new AbortController();
    preview.controller = controller;
    var target = Math.max(1, Math.min(page, preview.pages || 1));
    preview.page = target;
    function current() {
      return !controller.signal.aborted && state.preview === preview &&
        preview.controller === controller && previewVisible();
    }
    var url = preview.source + (preview.source.indexOf("?") >= 0 ? "&" : "?") + "page=" + target + "&width=900";
    area.setAttribute("aria-busy", "true");
    fetch(url, { signal: controller.signal }).then(async function (res) {
      if (!current()) return;
      if (!res.ok) return res.json().then(function (body) { throw new Error(body.detail || "页面不可用"); });
      var blob = await res.blob();
      // A late response must not even change the bounds of the next page.
      if (!current()) return;
      preview.pages = parseInt(res.headers.get("X-Page-Count"), 10) || preview.pages;
      preview.page = parseInt(res.headers.get("X-Page-Index"), 10) || target;
      if (preview.blob) URL.revokeObjectURL(preview.blob);
      preview.blob = URL.createObjectURL(blob);
      var image = new Image();
      image.alt = fmt("{0} 页", preview.page);
      image.className = "preview-image";
      image.src = preview.blob;
      area.replaceChildren(image);
      var label = fmt("第 {0} / {1} 页", preview.page, preview.pages);
      setText($("preview-badge"), label);
      setText($("preview-nav-status"), label);
      $("preview-prev").disabled = preview.page <= 1;
      $("preview-next").disabled = preview.page >= preview.pages;
    }).catch(function (error) {
      if (!current()) return;
      releasePreview();
      setText(area, tr("预览失败") + " · " + tr(error.message));
    }).finally(function () {
      if (preview.controller === controller) {
        preview.controller = null;
        area.removeAttribute("aria-busy");
      }
    });
  }

  function initPreviewNav() {
    var prev = $("preview-prev");
    var next = $("preview-next");
    if (prev) prev.addEventListener("click", function () { loadPreview(state.preview.page - 1, true); });
    if (next) next.addEventListener("click", function () { loadPreview(state.preview.page + 1, true); });
    document.addEventListener("visibilitychange", syncPreview);
    window.addEventListener("pagehide", releasePreview);
    window.addEventListener("pageshow", syncPreview);
  }

  /* ------------------------------------------------------- 偏好与主题 */
  function applyTheme(mode) {
    var resolved = mode === "system"
      ? (window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light")
      : mode;
    document.documentElement.dataset.theme = resolved;
    var button = $("topbar-theme");
    if (button) {
      button.innerHTML = icon(resolved === "dark" ? "i-moon" : "i-sun");
      button.title = tr("切换主题");
    }
  }

  function themeFromLabel(label) {
    if (label === "深色") return "dark";
    if (label === "浅色") return "light";
    return "system";
  }

  function loadPrefs() {
    return api("/api/prefs").then(function (prefs) {
      state.prefs = prefs || {};
      applyTheme(state.prefs.theme || "system");
      var autoUpdate = switchRowInput("启动时自动检查更新");
      if (autoUpdate) autoUpdate.checked = state.prefs.auto_update !== false;
      var openOutput = switchRowInput("翻译完成后打开输出目录");
      if (openOutput) openOutput.checked = !SHARED && state.prefs.open_output_dir === true;
      if (RUST_WEB && !SHARED && openOutput && openOutput.checked) pendingFolders = new Map();
      renderDownloadDirectory(state.prefs.download_directory || "");
      if (desktopBridgeAvailable()) {
        window.chrome.webview.postMessage(JSON.stringify({
          type: "set-download-directory",
          path: state.prefs.download_directory || "",
        }));
      }
      var themeSelect = $("theme");
      if (themeSelect) {
        themeSelect.value = state.prefs.theme === "dark" ? "深色" : (state.prefs.theme === "light" ? "浅色" : "跟随系统");
      }
    }).catch(function () { applyTheme("system"); }).finally(function () {
      $("open-output-dir").disabled = SHARED;
    });
  }

  function savePrefs(patch) {
    state.prefs = Object.assign({}, state.prefs, patch);
    return putJson("/api/prefs", patch).catch(function () { });
  }

  function initTopbar() {
    var github = $("topbar-github");
    if (github && github.getAttribute("href") === "#project-source") {
      github.href = "https://github.com/zrws/PDFMathTranslate-next/tree/codex/rust-easyui-desktop";
      github.target = "_blank";
    }
    var theme = $("topbar-theme");
    if (theme) {
      theme.addEventListener("click", function () {
        var next = document.documentElement.dataset.theme === "dark" ? "light" : "dark";
        applyTheme(next);
        savePrefs({ theme: next });
        var themeSelect = $("theme");
        if (themeSelect) themeSelect.value = next === "dark" ? "深色" : "浅色";
      });
    }
    document.addEventListener("pdfmath-language", function (event) {
      if (!SHARED) savePrefs({ ui_lang: event.detail });
      setupLanguages();
      updateSubmitButton();
      applyTheme(state.prefs.theme || "system");
      if (state.assets) setText($("assets-status"), assetMessage(state.assets));
      labelFiles();
      if (state.file) renderFileRow(state.file);
      if (state.task) renderProgress(state.task);
      if (state.preview.source) {
        var label = fmt("第 {0} / {1} 页", state.preview.page, state.preview.pages);
        setText($("preview-badge"), label);
        setText($("preview-nav-status"), label);
        var labels = previewLabels();
        Array.from($("preview-kind").options).forEach(function (item) { item.text = labels[item.value]; });
      }
      readTasks().then(function (tasks) {
        refreshQueue(tasks);
        refreshOutputs(tasks);
        refreshHistory(tasks);
      }).catch(function (error) { ui.error("读取历史失败", error.message); });
      refreshGlossary(glossaryOffset);
      refreshSettingLabels();
    });
    if (window.matchMedia) {
      window.matchMedia("(prefers-color-scheme: dark)").addEventListener("change", function () {
        if ((state.prefs.theme || "system") === "system") applyTheme("system");
      });
    }
  }

  function initThemeSelect() {
    var select = $("theme");
    if (!select) return;
    select.addEventListener("change", function () {
      applyTheme(themeFromLabel(select.value));
      savePrefs({ theme: themeFromLabel(select.value) });
    });
  }

  /* ----------------------------------------------------------- 任务队列 */
  // Keep just one history page and cursor strings. Active jobs remain visible
  // on every page, even while the user is viewing an older translation.
  var historyIndex = 0;
  var historyCursors = [""];
  var historyRows = [];
  var historyGeneration = 0;
  var historyRequest = null;
  function readTasks(index) {
    if (!RUST_WEB) return api("/api/tasks");
    if (index == null) index = historyRequest ? historyRequest.index : historyIndex;
    if (historyRequest && historyRequest.index === index) return historyRequest.promise;
    var generation = ++historyGeneration;
    var path = "/api/history?limit=50&cursor=" + encodeURIComponent(historyCursors[index] || "");
    var promise = api(path).then(function (page) {
      if (generation !== historyGeneration) return historyRequest ? historyRequest.promise : historyRows;
      if (index > 0 && !page.history.length) return readTasks(0);
      historyRows = page.active.concat(page.history);
      historyIndex = index;
      historyCursors.length = index + 1;
      if (page.next_cursor) historyCursors.push(page.next_cursor);
      var paged = historyCursors.length > 1;
      ["queue", "outputs"].forEach(function (section) {
        show($(section + "-pager"), paged);
        $(section + "-prev").disabled = !index;
        $(section + "-next").disabled = !page.next_cursor;
        setText($(section + "-count"), fmt("历史记录 · 第 {0} 页", index + 1));
      });
      setText($("download-all").lastChild, tr(paged ? "下载本页" : "全部下载"));
      return historyRows;
    }).finally(function () {
      if (generation === historyGeneration) historyRequest = null;
    });
    historyRequest = { index: index, promise: promise };
    return promise;
  }
  function initHistoryPages() {
    ["queue", "outputs"].forEach(function (section) {
      ["prev", "next"].forEach(function (step) {
        $(section + "-" + step).addEventListener("click", function () {
          var index = historyIndex + (step === "next" ? 1 : -1);
          if (index < 0 || index >= historyCursors.length) return;
          readTasks(index).then(function (rows) {
            refreshQueue(rows);
            refreshOutputs(rows);
            document.querySelector(".main").scrollTop = 0;
          }).catch(function (error) { ui.error("读取历史失败", error.message); });
        });
      });
    });
  }

  function refreshQueue(snapshot) {
    return (snapshot ? Promise.resolve(snapshot) : readTasks()).then(function (tasks) {
      var running = tasks.filter(function (t) { return t.status === "running" || t.status === "queued"; }).length;
      setText($("queue-meta"), tasks.length ? fmt("{0} 个任务 · {1} 个进行中", tasks.length, running) : tr("暂无任务"));
      var container = $("task-list");
       if (!container) return tasks;
       if (!tasks.length) {
         container.innerHTML = '<p class="hint">' + esc(tr("还没有翻译任务，去「翻译工作台」上传一份 PDF 试试。")) + '</p>';
         return tasks;
      }
      container.innerHTML = tasks.map(function (task) {
        var actions = "";
        if (RUST_WEB && task.has_source) {
          actions += '<button class="icon-btn" title="' + esc(tr("按当前设置载入原文")) + '" data-source-task="' + esc(task.id) + '">' + icon("i-folder-open") + "</button>";
        }
        if ((task.status === "failed" || task.status === "cancelled") && task.has_source !== false && !task.legacy_web) {
          actions += "<button class=\"icon-btn\" title=\"" + esc(tr("重试")) + "\" data-retry=\"" + esc(task.id) + "\">" + icon("i-loader") + "</button>";
        }
        if (task.status === "running" || task.status === "queued") {
          actions += '<button class="btn sm btn-outline" data-cancel="' + esc(task.id) + '">' + esc(tr("取消")) + '</button>';
        }
        if (task.status === "done") {
          if (task.outputs && task.outputs.dual) {
            actions += '<button class="icon-btn" title="' + esc(tr("下载双语版 PDF")) + '" data-download-task="' + esc(task.id) + '" data-download-kind="dual">' + icon("i-download") + "</button>";
          }
          if (task.outputs && task.outputs.mono) {
            actions += '<button class="icon-btn" title="' + esc(tr("下载单语版 PDF")) + '" data-download-task="' + esc(task.id) + '" data-download-kind="mono">' + icon("i-download") + "</button>";
          }
          if (task.outputs && task.outputs.glossary) {
            actions += '<button class="btn sm btn-outline" title="' + esc(tr("下载自动提取术语表")) + '" data-download-task="' +
              esc(task.id) + '" data-download-kind="glossary">' + icon("i-download") + "CSV</button>";
          }
          if (task.outputs && (task.outputs.dual || task.outputs.mono)) {
            actions += '<button class="icon-btn" title="' + esc(tr(RUST_WEB ? "预览译文" : "打开输出目录")) + '" data-reveal="' + esc(task.id) + '">' + icon(RUST_WEB ? "i-book" : "i-folder-open") + "</button>";
          }
        }
        return '<div class="task-row" data-task-id="' + esc(task.id) + '">' +
          '<div class="task-info">' +
          '<span class="dot ' + statusDotClass(task.status) + '"></span>' +
          '<span class="task-text">' +
          '<span class="task-name">' + esc(task.filename) + "</span>" +
          '<span class="task-status">' + esc(taskStatusText(task)) + "</span>" +
          '<span class="task-status task-metrics">' + esc(taskMetrics(task)) + "</span>" +
          '<span class="task-warning">' + esc(taskWarnings(task)) + "</span>" +
          "</span></div>" +
          '<div class="task-actions">' + actions + "</div></div>";
      }).join("");

      container.querySelectorAll("button[data-source-task]").forEach(function (button) {
        button.addEventListener("click", function () { reopenSource(button.dataset.sourceTask); });
      });
      container.querySelectorAll("button[data-cancel]").forEach(function (button) {
        button.addEventListener("click", function () {
          button.disabled = true;
          postJson("/api/tasks/" + encodeURIComponent(button.dataset.cancel) + "/cancel", {})
            .then(function (task) {
              if (state.task && task.id === state.task.id) { state.task = task; renderProgress(task); }
              refreshQueue();
            })
            .catch(function (error) { button.disabled = false; ui.error("取消失败", error.message); });
        });
      });

      Array.prototype.slice.call(container.querySelectorAll("button[data-reveal]")).forEach(function (button) {
        button.addEventListener("click", function () {
          var task = tasks.filter(function (t) { return t.id === button.dataset.reveal; })[0];
          if (task) revealOutput(task);
        });
      });

      Array.prototype.slice.call(container.querySelectorAll("button[data-download-task]")).forEach(function (button) {
        button.addEventListener("click", function () {
          var task = tasks.filter(function (item) { return item.id === button.dataset.downloadTask; })[0];
          if (task) triggerDownload(taskDownloadUrl(task, button.dataset.downloadKind));
        });
      });

      Array.prototype.slice.call(container.querySelectorAll("button[data-retry]")).forEach(function (button) {
        button.addEventListener("click", async function () {
          if (state.uploading || state.submitting) return;
          var parent = button.dataset.retry;
          var path = "/api/tasks/" + encodeURIComponent(parent) + "/retry";
          var file = state.files.find(function (entry) {
            return entry.relatedJobs && entry.relatedJobs.has(parent);
          });
          var source = file || { relatedJobs: new Set([parent]) };
          button.disabled = true;
          state.submitting = true;
          updateSubmitButton();
          try {
            if (!await confirmActiveJobs([{ file: source, payload: {} }], path)) return;
            var task = await postJson(path, {}, newFolderBatch());
            rememberJob(file, task.id);
            ui.info("已重新提交", task.filename);
            state.task = task;
            renderProgress(task);
            startPolling();
            refreshQueue();
          } catch (error) {
            ui.error("重试失败", error.message);
          } finally {
            button.disabled = false;
            state.submitting = false;
            updateSubmitButton();
          }
        });
      });
       return tasks;
    }).catch(function () { return []; });
  }

  /* --------------------------------------------------------- 翻译历史 */
  function refreshHistory(tasks) {
    if (historyIndex > 0) return Promise.resolve();
    return (tasks ? Promise.resolve(tasks) : readTasks()).then(function (tasks) {
      var done = tasks.filter(function (t) { return t.status === "done"; });
      setText($("history-desc"), tr("最近完成") + (done.length ? " · " + done.length : ""));
      var container = $("history-list");
      if (!container) return;
      if (!done.length) {
        container.innerHTML = '<p class="hint">' + esc(tr("还没有完成的翻译任务。")) + '</p>';
        return;
      }
      container.innerHTML = done.slice(0, 3).map(function (task) {
        var meta = [pagesLabel(task), fmtTime(task.finished_at)].filter(Boolean).join(" · ");
        return '<div class="history-row">' +
          '<span class="task-text">' +
          '<span class="task-name">' + esc(task.filename) + "</span>" +
          '<span class="task-status">' + esc(meta) + "</span>" +
          "</span>" +
          '<span class="chip chip-solid">' + esc(tr("已完成")) + '</span></div>';
      }).join("");
    }).catch(function () { });
  }

  /* --------------------------------------------------------- 文档输出 */
  function refreshOutputs(tasks) {
    return (tasks ? Promise.resolve(tasks) : readTasks()).then(function (tasks) {
      var done = tasks.filter(function (t) { return t.status === "done"; });
      var container = $("outputs-grid");
      if (!container) return;
      var cards = [];
      done.forEach(function (task) {
        var outputs = task.outputs || {};
        PDF_KINDS.forEach(function (kind) {
          if (!outputs[kind]) return;
          var label = tr(kind.startsWith("dual") ? "双语版" : "单语版");
          var mode = task.options && task.options.watermark_output_mode;
          var badge = tr(kind.endsWith("_no_watermark") || mode === "no_watermark" ? "无水印" : "含水印");
          var fileName = outputs[kind].split(/[\\/]/).pop();
          var meta = [pagesLabel(task), fmtTime(task.finished_at)].filter(Boolean).join(" · ");
          cards.push('<article class="file-card">' +
            '<div class="file-top">' +
            '<span class="file-badge">PDF</span>' +
            '<span class="file-meta">' +
            '<span class="file-name">' + esc(fileName) + "</span>" +
            '<span class="file-info">' + esc(meta) + "</span>" +
            "</span></div>" +
            '<div class="chips">' +
            '<span class="chip chip-solid">' + label + "</span>" +
            '<span class="chip chip-outline">' + badge + "</span>" +
            "</div>" +
            '<div class="file-actions">' +
            '<button class="btn sm btn-secondary" data-output-download="' + esc(task.id) + '" data-download-kind="' + kind + '">' + icon("i-download") + esc(tr("下载")) + "</button>" +
            '<button class="icon-btn outline" title="' + esc(tr(RUST_WEB ? "预览译文" : "在资源管理器中显示")) +
            '" data-reveal-output="' + esc(task.id) + '" data-output-kind="' + kind + '">' + icon(RUST_WEB ? "i-book" : "i-folder-open") + "</button>" +
            locateButton(task, kind) +
            "</div></article>");
        });
      });
      container.innerHTML = cards.length ? cards.join("") : '<p class="hint">' + esc(tr("还没有输出文件，翻译完成后会显示在这里。")) + '</p>';

      container.querySelectorAll("button[data-locate-task]").forEach(function (button) {
        button.addEventListener("click", function () {
          button.disabled = true;
          locateOutput(button.dataset.locateTask, button.dataset.locateKind)
            .finally(function () { button.disabled = false; });
        });
      });

      Array.prototype.slice.call(container.querySelectorAll("button[data-reveal-output]")).forEach(function (button) {
        button.addEventListener("click", function () {
          var task = done.filter(function (t) { return t.id === button.dataset.revealOutput; })[0];
          if (task) revealOutput(task, button.dataset.outputKind);
        });
      });

      Array.prototype.slice.call(container.querySelectorAll("button[data-output-download]")).forEach(function (button) {
        button.addEventListener("click", function () {
          var task = done.filter(function (item) { return item.id === button.dataset.outputDownload; })[0];
          if (task) triggerDownload(taskDownloadUrl(task, button.dataset.downloadKind));
        });
      });

    }).catch(function () { });
  }

  function initOutputs() {
    var all = $("download-all");
    if (!all) return;
    all.addEventListener("click", function () {
      readTasks().then(function (tasks) {
        var downloads = [];
        tasks.forEach(function (task) {
          if (task.status !== "done" || !task.outputs) return;
          PDF_KINDS.forEach(function (kind) {
            if (task.outputs[kind]) downloads.push(taskDownloadUrl(task, kind));
          });
        });
        if (!downloads.length) { ui.alert("暂无可下载文件", "翻译完成后才能下载。"); return; }
        ensureDownloadDirectory().then(function (ready) {
          if (!ready) { ui.info("已取消下载", "选择并保存默认下载目录后即可下载。"); return; }
          downloads.forEach(function (url, index) { setTimeout(function () { performDownload(url); }, index * 350); });
          ui.success("已开始下载", tr("文件") + " · " + downloads.length);
        });
      });
    });
  }

  /* ----------------------------------------------------------- 术语表 */
  var GLOSSARY_PAGE = 100;
  var glossaryOffset = 0;
  var glossarySequence = 0;
  function glossaryPage(offset) {
    return RUST_WEB ? "offset=" + offset + "&limit=" + GLOSSARY_PAGE : "";
  }
  function recentTerms(rows) {
    var homeTerms = $("terms-list");
    if (!homeTerms) return;
    homeTerms.innerHTML = rows.length ? rows.slice(0, 8).map(function (row) {
      return '<span class="chip chip-solid">' + esc(row.source) + ' → ' + esc(row.target) + '</span>';
    }).join("") : '<p class="hint">' + esc(tr("还没有常用术语。")) + '</p>';
  }
  function refreshGlossary(offset, response) {
    if (SHARED) return Promise.resolve();
    var start = Math.max(0, offset || 0);
    var sequence = ++glossarySequence;
    var query = RUST_WEB ? $("glossary-search").value.trim() : "";
    var params = RUST_WEB ? "?" + glossaryPage(start) : "";
    if (query) params += "&q=" + encodeURIComponent(query);
    // Upload and deletion responses reflect the whole glossary. Request the
    // filtered page again when a search is active.
    if (query && response) recentTerms(response.rows);
    var request = response && !query ? Promise.resolve(response) : api("/api/glossary" + params);
    return request.then(function (data) {
      if (sequence !== glossarySequence) return;
      var rows = RUST_WEB ? data.rows : data;
      var total = RUST_WEB ? data.total : rows.length;
      if (start && start >= total) return refreshGlossary(Math.floor(Math.max(0, total - 1) / GLOSSARY_PAGE) * GLOSSARY_PAGE);
      glossaryOffset = start;
      show($("glossary-pager"), RUST_WEB && total > GLOSSARY_PAGE);
      $("glossary-prev").disabled = !start;
      $("glossary-next").disabled = start + rows.length >= total;
      setText($("glossary-count"), (start + 1) + "–" + (start + rows.length) + " / " + total);
      if (!query && !start) recentTerms(rows);
      var container = $("glossary-body");
      if (!container) return;
      var head = '<div class="table-row table-head">' +
        '<span class="table-cell">' + esc(tr("原文")) + '</span>' +
        '<span class="table-cell">' + esc(tr("译文")) + '</span>' +
        '<span class="table-cell action">' + esc(tr("操作")) + '</span></div>';
      if (!rows.length) {
        var message = query ? "没有匹配的术语。" : "还没有术语，点击「上传术语表」导入 CSV。";
        container.innerHTML = head + '<p class="hint" style="padding:14px 24px">' + esc(tr(message)) + '</p>';
        return;
      }
      container.innerHTML = head + rows.map(function (row) {
        return '<div class="table-row">' +
          '<span class="table-cell"><span class="term-value">' + esc(row.source) + '</span>' + (row.file ? '<small class="hint">' + esc(row.file) + '</small>' : "") + "</span>" +
          '<span class="table-cell"><span class="term-value">' + esc(row.target) + "</span></span>" +
          '<span class="table-cell action">' +
          '<button class="icon-btn" title="' + esc(tr("删除")) + '" data-term="' + esc(row.source.slice(0, 128)) + '">' + icon("i-trash") + "</button>" +
          "</span></div>";
      }).join("");

      Array.prototype.slice.call(container.querySelectorAll("button[data-term]")).forEach(function (button, index) {
        // HTML normalizes CRLF inside attributes. Preserve quoted multiline
        // entries by deleting the term taken directly from the JSON response.
        var term = rows[index].source;
        var file = rows[index].file;
        button.addEventListener("click", function () {
          ui.confirm({
            title: "删除该术语？",
            desc: file + " · " + term,
            confirmText: "删除",
            destructive: true,
          }).then(function (ok) {
            if (!ok) return;
            var path = RUST_WEB ? "/api/glossary?" + glossaryPage(query ? 0 : start) :
              "/api/glossary/" + encodeURIComponent(term) + "?file=" + encodeURIComponent(file);
            var request = { method: "DELETE" };
            if (RUST_WEB) {
              request.headers = { "Content-Type": "application/json" };
              request.body = JSON.stringify({ source: term, file: file });
            }
            api(path, request)
              .then(function (data) {
                refreshGlossary(start, RUST_WEB ? data : null);
                ui.success("已删除术语", term);
              })
              .catch(function (error) { ui.error("删除失败", error.message); });
          });
        });
      });
    }).catch(function (error) {
      if (sequence === glossarySequence) setText($("glossary-body"), tr("读取术语表失败") + " · " + tr(error.message));
    });
  }

  function initGlossary() {
    var search = $("glossary-search");
    var timer;
    if (RUST_WEB && !SHARED) {
      show(search, true);
      function scheduleSearch(event) {
        clearTimeout(timer);
        ++glossarySequence;
        if (event.isComposing) return;
        timer = setTimeout(function () { refreshGlossary(0); }, 250);
      }
      search.addEventListener("input", scheduleSearch);
      search.addEventListener("compositionend", scheduleSearch);
    }
    $("glossary-prev").addEventListener("click", function () { refreshGlossary(glossaryOffset - GLOSSARY_PAGE); });
    $("glossary-next").addEventListener("click", function () { refreshGlossary(glossaryOffset + GLOSSARY_PAGE); });
    var picker = document.createElement("input");
    picker.type = "file";
    picker.accept = ".csv,.txt";
    picker.style.display = "none";
    document.body.appendChild(picker);
    picker.addEventListener("change", function () {
      if (!picker.files || !picker.files[0]) return;
      var file = picker.files[0];
      var form = new FormData();
      form.append("file", file);
      var pending = ui.loading("正在导入术语表", file.name);
      api("/api/glossary" + (RUST_WEB ? "?" + glossaryPage(0) : ""), { method: "POST", body: form })
        .then(function (data) {
          pending.close();
          refreshGlossary(0, RUST_WEB ? data : null);
          ui.success("术语表已导入", tr("术语表") + " · " + (RUST_WEB ? data.total : data.length));
        })
        .catch(function (error) { pending.close(); ui.error("导入失败", error.message); });
      picker.value = "";
    });
    ["glossary-upload-btn", "glossary-import-btn"].forEach(function (id) {
      var button = $(id);
      if (button) button.addEventListener("click", function () { picker.click(); });
    });
    var downloadBtn = $("glossary-download-btn");
    if (downloadBtn) {
      downloadBtn.addEventListener("click", function () {
        api("/api/tasks").then(function (tasks) {
          var withGlossary = tasks.filter(function (t) { return t.outputs && t.outputs.glossary; })[0];
          if (!withGlossary) {
            ui.alert("暂无自动提取的术语表", "在翻译工作台开启「自动术语提取」与「提供自动提取词表下载」，翻译后即可获取词表。");
            return;
          }
          triggerDownload(taskDownloadUrl(withGlossary, "glossary"));
        });
      });
    }
  }

  /* ------------------------------------------------------------- 设置 */
  var FONT_OPTIONS = [
    { value: "", label: "跟随默认" },
    { value: "sans-serif", label: "无衬线（思源黑体 / sans-serif）" },
    { value: "serif", label: "衬线（宋体 / serif）" },
    { value: "script", label: "手写体（script）" },
  ];

  function normalizeWorkbenchLang(value) {
    if (value === "zh") return "zh-CN";
    return value;
  }

  function fillOptions(select, options, currentValue) {
    if (!select) return;
    var list = options.slice();
    if (currentValue && !list.some(function (option) { return option.value === currentValue; })) {
      list.unshift({ value: currentValue, label: currentValue });
    }
    select.innerHTML = list.map(function (option) {
      return "<option value=\"" + esc(option.value) + "\"" + (option.value === currentValue ? " selected" : "") + ">" + esc(tr(option.label)) + "</option>";
    }).join("");
  }

  function fillSelect(select, values, current) {
    if (!select) return;
    var list = values.slice();
    if (current && list.indexOf(current) < 0) list.unshift(current);
    select.innerHTML = list.map(function (value) {
      return '<option value="' + esc(value) + '"' + (value === current ? " selected" : "") + ">" + esc(value) + "</option>";
    }).join("");
  }

  function loadTranslationDefaults(settings) {
    if ($("qps")) $("qps").value = settings.requested_qps || settings.qps;
    $("rate").value = settings.pool_max_workers == null ? "qps" : "custom";
    $("qps").dataset.unit = "qps";
    if ($("workers")) $("workers").value = settings.pool_max_workers == null ? "" : settings.pool_max_workers;
    syncRate("");
    fillOptions($("font"), FONT_OPTIONS, settings.primary_font_family || "");
    if (RUST_WEB) $("resource-tier").value = settings.resource_tier || "balanced";
  }

  function savedOnlyValues() {
    // Compare settings used only after saving. Per-job controls (including
    // terminology limits) travel with the file. Never copy typed credentials.
    var fields = document.querySelectorAll(
      "#rate,#qps,#workers,#font,#resource-tier," +
      "#svc,#baseurl,#model,#apikey,#remove-key,#rpc-doclayout,#prompt," +
      "#term-svc,#term-baseurl,#term-model,#term-apikey,#remove-term-key,[data-provider-key]"
    );
    return Array.from(fields, function (field) {
      if (field.type === "password") return !!field.value.trim();
      return field.type === "checkbox" ? field.checked : field.value;
    });
  }

  function reviewDraft() {
    if (!RUST_WEB || SHARED || !state.savedDefaults) return false;
    var values = savedOnlyValues();
    if (values.length === state.savedDefaults.length &&
        values.every(function (value, index) { return value === state.savedDefaults[index]; })) return false;
    // Never submit or save from this dialog. The next submission requires
    // a fresh click, even after explicitly discarding the edited fields.
    ui.confirm({
      title: "翻译设置尚未保存",
      desc: "文件未提交。请返回设置，在页面底部保存后重试。放弃更改会还原服务、排版地址、提示词、正文限流、资源占用和字体。",
      cancelText: "返回设置",
      confirmText: "放弃更改",
      cancelFirst: true,
      destructive: true,
    }).then(function (discard) {
      if (!discard) { showPage("settings"); return; }
      var saved = state.settings;
      fillSelect($("svc"), saved.services || [], saved.service);
      $("term-svc").value = saved.term_service || "";
      $("rpc-doclayout").value = saved.sensitive_input_disabled ? "" : saved.rpc_doclayout || "";
      $("prompt").value = saved.custom_system_prompt || "";
      loadTranslationDefaults(saved);
      syncService();
      syncTermService();
      ui.info("已放弃翻译设置更改", "请核对当前设置，再开始翻译。");
    });
    return true;
  }

  function loadSettings(saved) {
    // Use the acknowledged version, not a later write between PUT and GET.
    return (saved && saved.settings_etag ? Promise.resolve(saved) : api("/api/settings")).then(function (settings) {
      var initial = !state.settings;
      state.settings = settings;
      fillSelect($("svc"), settings.services || [], settings.service);
      if ($("apikey")) {
        $("apikey").value = "";
        $("apikey").placeholder = settings.api_key_set ? settings.api_key_masked + "（留空则不修改）" : "sk-...";
      }
      if ($("baseurl")) $("baseurl").value = settings.base_url || "";
      if ($("model")) $("model").value = settings.model || "";
      if ($("prompt")) $("prompt").value = settings.custom_system_prompt || "";
      loadTranslationDefaults(settings);

      // Keep the workbench in sync with persisted translation defaults. Without
      // this, submitting from the home page silently overwrites saved settings.
      [["langfrom", settings.lang_in], ["langto", settings.lang_out]].forEach(function (pair) {
        var select = $(pair[0]);
        var code = normalizeWorkbenchLang(pair[1]);
        if (!select || !code) return;
        // Keep configured locale variants available in both directions.
        ["langfrom", "langto"].forEach(function (id) {
          var menu = $(id);
          if ((code === "auto" && id === "langto") || (code === "es-419" && id === "langfrom")) return;
          if (!Array.from(menu.options).some(function (item) { return item.value === code; })) {
            menu.add(new Option(code, code));
          }
        });
        select.value = code;
      });
      var pageRange = $("pagerange");
      // Page selection is per submission. Saving a model or rate must not
      // replace a trial page with a configured full-document range.
      if (initial && pageRange && settings.pages) {
        if (settings.pages === "1") pageRange.value = "仅第一页";
        else if (settings.pages === "1-5") pageRange.value = "前 5 页（快速试译）";
        else if (/^(全部|all|1-)$/.test(String(settings.pages))) pageRange.value = "全部页面";
        else {
          pageRange.value = "自定义页码";
          if ($("customrange")) $("customrange").value = settings.pages;
        }
        pageRange.dispatchEvent(new Event("change"));
      }
      var dual = switchRowInput("双语对照输出");
      if (dual && typeof settings.no_dual === "boolean") dual.checked = !settings.no_dual;
      var mono = switchRowInput("单语纯净输出");
      if (mono && typeof settings.no_mono === "boolean") mono.checked = !settings.no_mono;
      $("watermark-mode").value = settings.watermark_output_mode || "watermarked";
      if (RUST_WEB) {
        var editLayout = !SHARED && !settings.sensitive_input_disabled;
        show($("layout-remote"), !!settings.rpc_doclayout_enabled);
        show($("layout-invalid"), !!settings.rpc_doclayout_invalid);
        show($("layout-invalid-hint"), !!settings.rpc_doclayout_invalid);
        show($("layout-address"), editLayout);
        $("rpc-doclayout").disabled = !editLayout;
        $("rpc-doclayout").value = editLayout ? settings.rpc_doclayout || "" : "";
        show($("layout-options"), true);
        document.querySelectorAll("[data-pdf-option]").forEach(function (input) {
          input.checked = !!settings[input.dataset.pdfOption];
        });
        document.querySelectorAll("[data-pdf-value]").forEach(function (input) {
          var value = settings[input.dataset.pdfValue];
          input.value = value == null ? "" : value;
        });
        $("term-rate").value = "custom";
        $("term-qps").dataset.unit = "qps";
        syncRate("term-");
        var termServices = (settings.term_services || []).map(function (value) {
          return { value: value, label: value };
        });
        termServices.unshift({ value: "", label: "跟随正文翻译" });
        fillOptions($("term-svc"), termServices, settings.term_service || "");
        show($("term-options"), true);
        syncTermService();
        show($("web-policy"), true);
        refreshSettingLabels();
        ["svc", "apikey", "baseurl", "model", "term-svc", "term-apikey",
          "term-baseurl", "term-model", "reset-settings"].forEach(function (name) {
          $(name).disabled = settings.sensitive_input_disabled;
        });
        show($("promo-use").closest(".promo"), !settings.sensitive_input_disabled && settings.services.includes("SiliconFlowFree"));
        show($("reset-settings"), !settings.sensitive_input_disabled && settings.services.includes("SiliconFlowFree"));
        show($("download-directory").closest(".field"), false);
        show(switchRowInput("启动时自动检查更新").closest(".switch-row"), false);
        show($("open-output-dir").closest(".switch-row"), !SHARED);
        show($("web-download-note"), true);
        syncService();
        if (!SHARED) state.savedDefaults = savedOnlyValues();
      }
      updateSubmitButton();
      var autoTerms = switchRowInput("自动术语提取");
      if (autoTerms && typeof settings.auto_term_extraction === "boolean") autoTerms.checked = settings.auto_term_extraction;
      var autoUpdate = switchRowInput("启动时自动检查更新");
      if (autoUpdate) autoUpdate.checked = state.prefs.auto_update !== false;
      var openOutput = switchRowInput("翻译完成后打开输出目录");
      if (!RUST_WEB && openOutput) openOutput.checked = state.prefs.open_output_dir === true;

    }).catch(function (error) {
      ui.error("无法连接后端", error.message);
    });
  }

  function writeSettings(payload) {
    state.savingSettings = true;
    updateSubmitButton();
    return putJson("/api/settings", payload).then(loadSettings).finally(function () {
      state.savingSettings = false;
      updateSubmitButton();
    });
  }

  function saveSettings() {
    if (SHARED || state.savingSettings || !inputsValid(true)) return;
    if (!state.settings) { ui.error("设置尚未载入", "请刷新页面后重试。"); return; }
    var payload = {
      service: $("svc") ? $("svc").value : null,
      base_url: $("baseurl") ? $("baseurl").value : null,
      model: $("model") ? $("model").value : null,
      custom_system_prompt: $("prompt") ? $("prompt").value : null,
      primary_font_family: $("font") ? $("font").value : null,
      lang_in: $("langfrom") ? $("langfrom").value : null,
      lang_out: $("langto") ? $("langto").value : null,
      no_dual: !switchChecked("双语对照输出", true),
      no_mono: !switchChecked("单语纯净输出", true),
      watermark_output_mode: $("watermark-mode").value,
      auto_term_extraction: switchChecked("自动术语提取", false),
    };
    var key = $("apikey") ? $("apikey").value.trim() : "";
    if (key) payload.api_key = key;
    if ($("remove-key").checked) payload.api_key = "";
    if (RUST_WEB) {
      appendLayoutOptions(payload);
      payload.resource_tier = $("resource-tier").value;
      if (state.settings.sensitive_input_disabled) {
        ["api_key", "service", "base_url", "model"].forEach(function (name) { delete payload[name]; });
      } else {
        var address = $("rpc-doclayout").value.trim();
        if (state.settings.rpc_doclayout_invalid || address !== (state.settings.rpc_doclayout || "")) {
          payload.rpc_doclayout = address;
        }
        var guide = state.settings.channel_guides[payload.service] || {};
        if (!guide.endpoint) delete payload.base_url;
        if (!guide.model) delete payload.model;
        if (payload.service !== state.settings.service && !key) payload.api_key = "";
        payload.provider_options = readProviderOptions("provider-options");
        payload.term_service = $("term-svc").value;
        if (payload.term_service) {
          var termGuide = state.settings.channel_guides[payload.term_service] || {};
          if (termGuide.model) payload.term_model = $("term-model").value;
          if (termGuide.endpoint) payload.term_base_url = $("term-baseurl").value;
          var termKey = $("term-apikey").value.trim();
          if (termKey || payload.term_service !== state.settings.term_service) payload.term_api_key = termKey;
          if ($("remove-term-key").checked) payload.term_api_key = "";
          payload.term_provider_options = readProviderOptions("term-provider-options");
        }
      }
    }
    var mainRate = rateValues("");
    if (mainRate.qps != null) payload.qps = mainRate.qps;
    if (RUST_WEB || mainRate.pool != null) payload.pool_max_workers = mainRate.pool;

    var autoUpdate = switchRowInput("启动时自动检查更新");
    var openOutput = switchRowInput("翻译完成后打开输出目录");
    if (!RUST_WEB) savePrefs({
      auto_update: autoUpdate ? autoUpdate.checked : true,
      open_output_dir: openOutput ? openOutput.checked : false,
    });

    var pending = ui.loading("正在保存设置", state.settings.config_auto_save === false ? "更新本次会话…" : "写入本机配置文件…");
    return writeSettings(payload)
      .then(function () {
        pending.close();
        ui.success("设置已保存", "翻译引擎与限流参数已生效");
      })
      .catch(function (error) { pending.close(); ui.error("保存失败", error.message); });
  }

  function resetKey(id, clearId, saved, service) {
    var input = $(id);
    var clear = $(clearId);
    clear.checked = false;
    input.disabled = state.settings.sensitive_input_disabled;
    show(clear.closest("label"), saved && !input.disabled);
    clear.onchange = function () {
      input.disabled = clear.checked;
      if (clear.checked) input.value = "";
    };
    input.dataset.hint = saved ? "••••••••（留空则不修改）"
      : service === "TencentMechineTranslation" ? "SecretId:SecretKey" : "输入新的服务密钥";
    input.placeholder = tr(input.dataset.hint);
  }

  function refreshSettingLabels() {
    if (!state.settings) return;
    var settings = state.settings;
    var policy = settings.effective_policy || {};
    setText($("policy-summary"), fmt("当前上限 · {0} 个计算线程 · {1} QPS · {2} 个并发请求",
      policy.local_compute_threads, policy.api_qps_cap, policy.api_inflight_limit));
    var notice = [];
    if (!settings.config_auto_save) notice.push(tr("修改仅在本次会话中生效"));
    if (settings.sensitive_input_disabled) notice.push(tr("服务和凭据由本机启动配置锁定"));
    setText($("session-notice"), notice.join(" · "));
    fillOptions($("font"), FONT_OPTIONS, $("font").value);
    $("term-svc").options[0].text = tr("跟随正文翻译");
    ["apikey", "term-apikey"].forEach(function (id) {
      if ($(id).dataset.hint) $(id).placeholder = tr($(id).dataset.hint);
    });
    document.querySelectorAll("[data-provider-key]").forEach(function (input) {
      var label = input.closest("label");
      label.firstChild.textContent = tr(label.dataset.label);
      if (input.tagName === "SELECT") {
        input.options[0].text = tr("使用默认值");
        input.options[1].text = tr("开启");
        input.options[2].text = tr("关闭");
      } else { input.placeholder = tr("使用默认值"); }
    });
  }

  function syncService() {
    if (!RUST_WEB || !state.settings) return;
    var selected = $("svc").value;
    var guide = state.settings.channel_guides[selected] || {};
    var same = selected === state.settings.service;
    $("apikey").value = "";
    resetKey("apikey", "remove-key", same && state.settings.api_key_set, selected);
    $("baseurl").value = same ? state.settings.base_url || "" : guide.defaultUrl || "";
    $("model").value = same ? state.settings.model || "" : guide.defaultModel || "";
    renderProviderOptions("provider-options", guide, same ? state.settings.provider_options : {});
    show($("provider-extra"), $("provider-options").childElementCount > 0);
    show($("apikey").closest(".field"), guide.key);
    show($("baseurl").closest(".field"), guide.endpoint);
    show($("model").closest(".field"), guide.model);
  }

  function syncTermService() {
    if (!RUST_WEB || !state.settings) return;
    var selected = $("term-svc").value;
    var guide = state.settings.channel_guides[selected] || {};
    var same = selected === state.settings.term_service;
    $("term-apikey").value = "";
    resetKey("term-apikey", "remove-term-key", same && state.settings.term_api_key_set, selected);
    $("term-baseurl").value = same ? state.settings.term_base_url || "" : guide.defaultUrl || "";
    $("term-model").value = same ? state.settings.term_model || "" : guide.defaultModel || "";
    show($("term-apikey").closest("label"), guide.key);
    show($("term-baseurl").closest("label"), guide.endpoint);
    show($("term-model").closest("label"), guide.model);
    renderProviderOptions("term-provider-options", guide, same ? state.settings.term_provider_options : {});
  }

  var OPTION_LABELS = {
    num_predict: "最大输出词元数",
    ali_domains: "专业领域",
    azure_openai_api_version: "API 版本",
    send_enable_thinking_param: "发送思考模式参数",
    enable_thinking: "启用深度思考",
    thinking_mode: "思考模式",
    enable_json_mode: "JSON 模式",
    send_temprature: "发送温度参数",
    send_temperature: "发送温度参数",
    send_reasoning_effort: "发送推理强度参数",
    temperature: "采样温度",
    reasoning_effort: "推理强度",
    timeout: "请求超时（秒）",
  };

  // 仅渲染服务端列出的可编辑参数，不接收命令、凭据或任意的配置键。
  function renderProviderOptions(id, guide, current) {
    var parent = $(id);
    parent.replaceChildren();
    Object.keys(guide.types || {}).forEach(function (key) {
      var type = guide.types[key];
      var name = Object.keys(OPTION_LABELS).find(function (suffix) {
        return key === suffix || key.endsWith("_" + suffix);
      });
      var label = document.createElement("label");
      label.dataset.label = OPTION_LABELS[name] || key;
      label.textContent = tr(label.dataset.label);
      label.title = key;
      var input = document.createElement(type === "bool" ? "select" : "input");
      if (type === "bool") {
        input.className = "select";
        input.add(new Option(tr("使用默认值"), ""));
        input.add(new Option(tr("开启"), "true"));
        input.add(new Option(tr("关闭"), "false"));
      } else {
        input.className = "input";
        input.type = type === "int" ? "number" : "text";
        input.placeholder = tr("使用默认值");
      }
      input.dataset.providerKey = key;
      input.dataset.providerType = type;
      var value = current && Object.prototype.hasOwnProperty.call(current, key) ? current[key] : guide.defaults[key];
      input.value = value == null ? "" : String(value);
      input.disabled = !!state.settings.sensitive_input_disabled;
      label.appendChild(input);
      parent.appendChild(label);
    });
  }

  function readProviderOptions(id) {
    var fields = {};
    $(id).querySelectorAll("[data-provider-key]").forEach(function (input) {
      var type = input.dataset.providerType;
      var value = input.value.trim();
      fields[input.dataset.providerKey] = !value ? null :
        type === "int" ? Number(value) : type === "bool" ? value === "true" : value;
    });
    return fields;
  }

  // Keep Gradio's integer conversion for both the main and term channels.
  // The host then applies the resource policy ceiling to those settings.
  function rateValues(prefix) {
    var mode = $(prefix + "rate").value;
    var qps = Number($(prefix + "qps").value) || null;
    var pool = Number($(prefix + "workers").value) || null;
    if (mode === "rpm") {
      qps = Math.max(1, Math.floor(qps / 60));
      pool = Math.min(1000, qps * 10);
    } else if (mode === "threads") {
      pool = Math.min(1000, Math.max(1, Math.min(Math.floor(pool * 0.9), pool - 20)));
      qps = pool;
    } else if (mode === "qps") {
      pool = null;
    }
    return { qps: qps, pool: pool };
  }

  function syncRate(prefix) {
    var mode = $(prefix + "rate").value;
    var rpm = mode === "rpm";
    var qps = $(prefix + "qps");
    var workers = $(prefix + "workers");
    if (!prefix) qps.max = rpm ? "60000" : "1000";
    qps.disabled = mode === "threads";
    qps.required = !qps.disabled && (!prefix || mode !== "custom");
    workers.disabled = mode !== "threads" && mode !== "custom";
    workers.min = mode === "threads" ? "1" : "0";
    workers.required = mode === "threads";
    var parent = prefix ? "label" : ".field";
    show(qps.closest(parent), !qps.disabled);
    show(workers.closest(parent), !workers.disabled);
    if (qps.value && rpm !== (qps.dataset.unit === "rpm") && qps.dataset.unit) {
      qps.value = rpm ? Number(qps.value) * 60 : Math.max(1, Math.floor(Number(qps.value) / 60));
    }
    qps.dataset.unit = rpm ? "rpm" : "qps";
    setText(prefix ? $("term-unit") : document.querySelector('label[for="qps"]'), rpm ? "RPM" : "QPS");
  }

  function initSettings() {
    $("clear-layout").addEventListener("click", function () {
      $("rpc-doclayout").value = "";
      $("rpc-doclayout").focus();
    });
    $("svc").addEventListener("change", syncService);
    $("term-svc").addEventListener("change", syncTermService);
    $("rate").addEventListener("change", function () { syncRate(""); });
    $("term-rate").addEventListener("change", function () { syncRate("term-"); });
    var save = $("save-settings");
    if (save) save.addEventListener("click", saveSettings);
    var topbar = $("topbar-save");
    if (topbar) topbar.addEventListener("click", saveSettings);
    if (RUST_WEB && !SHARED) {
      var folder = $("open-output-dir");
      folder.addEventListener("change", async function () {
        if (folder.disabled) return;
        folder.disabled = true;
        pendingFolders = null;
        try {
          var saved = await putJson("/api/prefs", { open_output_dir: folder.checked });
          folder.checked = state.prefs.open_output_dir = saved.open_output_dir === true;
          if (folder.checked) pendingFolders = new Map();
        } catch (error) {
          folder.checked = false;
          ui.error("保存失败", error.message);
        } finally {
          folder.disabled = false;
        }
      });
    }
    var chooseDirectory = $("choose-download-directory");
    if (chooseDirectory) {
      chooseDirectory.addEventListener("click", function () {
        chooseDownloadDirectory().then(function (path) {
          if (!path) return;
          savePrefs({ download_directory: path }).then(function () {
            ui.success("下载目录已保存", path);
          });
        });
      });
    }
    var reset = $("reset-settings");
    if (reset) {
      reset.addEventListener("click", function () {
        ui.confirm({
          title: "恢复默认设置？",
          desc: "将切换到 SiliconFlow 免费引擎，并清除自定义提示词与已保存的 API Key。",
          confirmText: "恢复默认",
          destructive: true,
        }).then(function (ok) {
          if (!ok || state.savingSettings) return;
          writeSettings({
            service: "SiliconFlowFree",
            api_key: "",
            base_url: "",
            model: "",
            custom_system_prompt: "",
            qps: 4,
          })
            .then(function () { ui.success("已恢复默认设置", "SiliconFlow Free"); })
            .catch(function (error) { ui.error("恢复失败", error.message); });
        });
      });
    }
  }

  /* --------------------------------------------------------- 清空记录 */
  function initQueue() {
    var clear = $("clear-history");
    if (!clear) return;
    clear.addEventListener("click", function () {
      api("/api/tasks").then(function (tasks) {
        if (!tasks.some(function (task) { return ["done", "failed", "cancelled"].includes(task.status); })) {
          ui.alert("暂无记录", "当前没有可清空的任务记录。");
          return;
        }
        ui.confirm({
          title: "清空翻译记录？",
          desc: RUST_WEB ? "已完成、取消或失败的记录将从网页中移除，正在翻译和排队的任务不受影响。请先下载要保留的文件。" :
            "将删除全部 " + tasks.length + " 条任务记录（已生成的文件不会被删除）。",
          confirmText: "清空记录",
          destructive: true,
        }).then(function (ok) {
          if (!ok) return;
          api("/api/tasks", { method: "DELETE" })
            .then(function () {
              ui.success("已清空记录", "任务历史已重置");
              historyRequest = null;
              readTasks(0).then(function (rows) {
                refreshQueue(rows);
                refreshHistory(rows);
                refreshOutputs(rows);
              });
            })
            .catch(function (error) { ui.error("清空失败", error.message); });
        });
      });
    });
  }

  /* --------------------------------------------------------------- 启动 */
  function init() {
    if (SHARED) {
      show($("shared-notice"), true);
      show($("terms-list").closest(".card"), false);
      show($("glossary-body").closest(".card"), false);
      show(document.querySelector('[data-page="settings"]'), false);
      show($("promo-use").closest(".promo"), false);
      ["topbar-save", "glossary-upload-btn", "glossary-import-btn",
        "glossary-hint"].forEach(function (id) { show($(id), false); });
      document.querySelectorAll('[data-pdf-value^="formular_"]').forEach(function (input) {
        show(input.closest("label"), false);
      });
    }
    initHome();
    updateSubmitButton();
    initAssets();
    initSettings();
    initGlossary();
    initQueue();
    initOutputs();
    initHistoryPages();
    initTopbar();
    initThemeSelect();
    showPage((window.location.hash || "").replace(/^#/, "") || DEFAULT_PAGE);
    applyTheme("system");
    loadPrefs();
    loadSettings();
    synchronizeHistory();
    if (RUST_WEB) {
      window.addEventListener("online", synchronizeHistory);
      document.addEventListener("visibilitychange", function () {
        if (!document.hidden) synchronizeHistory();
      });
    }
    refreshGlossary();
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", init);
  } else {
    init();
  }
})();
