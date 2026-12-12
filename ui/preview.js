
(() => {
  "use strict";

  const q = window.Qingyu;
  const { t, onChange, quantity } = window.FileSkiffI18n;
  const context = new WeakMap();
  const pendingReads = new WeakMap();
  let commonFormats = new Set(), localFormats = new Set(), textNames = new Set();

  function configure(formats) {
    commonFormats = new Set(formats.common);
    localFormats = new Set(formats.local);
    textNames = new Set(formats.names);
  }
  function supports(entry, member = false) {
    if (!entry) return false;
    if (entry.isDir) return true;
    const name = q.basename(entry.name || entry.path).toLowerCase();
    const dot = name.lastIndexOf(".");
    // Keep extensionless files and dotfiles eligible for bounded text detection.
    if (dot <= 0 || textNames.has(name)) return true;
    const suffix = name.slice(dot + 1);
    return commonFormats.has(suffix) || (!member && localFormats.has(suffix));
  }

  function info(target, entry, member = false) {
    clear(target);
    const summary = node("section", "preview-info");
    const fields = node("dl", "preview-properties");
    function field(title, value) {
      if (value) fields.append(node("dt", "", title), node("dd", "", value));
    }
    if (member) {
      field(t("名称", "Name"), entry.name);
      if (Number.isFinite(entry.size)) field(t("大小", "Size"), q.formatSize(entry.size));
    } else {
      field(t("所在位置", "Location"), q.parentOf(entry.path));
      const modified = entry.modified ?? entry.modifiedUnixMs;
      if (Number.isFinite(modified) && modified > 0) {
        field(t("修改时间", "Modified"), new Date(modified).toLocaleString(document.documentElement.lang));
      }
    }
    summary.append(fields, note(t("仅显示文件信息，未读取内容。", "File details only. Contents were not read.")));
    if (!member) {
      const props = button(t("属性", "Properties"), () => {
        q.rpc("properties", {path:entry.path}).catch(error => notify(error.message, true));
      });
      props.title = "Alt+Enter";
      summary.append(props);
    }
    target.append(summary);
  }

  function failure(target, error, retry) {
    clear(target);
    target.append(note(error.message));
    if (error.previewTimeout || error.code === "preview_timeout") {
      const again = button(t("重试", "Retry"), () => {
        again.disabled = true;
        retry();
      });
      target.append(again);
    }
  }
  let item, modalOptions, lastData, epoch = 0, stepping = false, editor = null;
  let feedbackTimer;
  const trail = [];
  let activePlayer, playbackEpoch = 0;

  function node(tag, cls, text) {
    const value = document.createElement(tag);
    if (cls) value.className = cls;
    if (text !== undefined) value.textContent = text;
    return value;
  }

  function button(text, action, cls = "tool-button") {
    const element = node("button", cls, text);
    element.type = "button";
    element.addEventListener("click", action);
    return element;
  }

  function note(text) {
    return node("p", "preview-note", text);
  }

  function iconButton(icon, label, action, hint = label) {
    const control = button("", action, "icon-button");
    const glyph = node("span", "icon icon-" + icon);
    glyph.setAttribute("aria-hidden", "true");
    control.append(glyph);
    control.title = hint;
    control.setAttribute("aria-label", label);
    return control;
  }

  function notify(text, error = false) {
    if (!dialog.open) return q.toast(text, error);
    clearTimeout(feedbackTimer);
    feedback.textContent = text;
    feedback.hidden = false;
    feedback.classList.toggle("error", error);
    feedbackTimer = setTimeout(() => { feedback.hidden = true; }, error ? 4500 : 2000);
  }

  function mediaUri(value) {
    return typeof value === "string" && /^\/preview-media\/[0-9a-f]{32}$/.test(value);
  }

  function imageUri(value) {
    return typeof value === "string" && /^data:image\/[a-z0-9+.-]+;base64,/i.test(value);
  }

  function release(data) {
    if (mediaUri(data?.uri)) q.rpc("preview_release_media", { uri: data.uri }).catch(() => {});
  }

  function clear(container) {
    pendingReads.get(container)?.cancel();
    container.removeAttribute("aria-busy");
    const state = context.get(container);
    context.delete(container);
    state?.observer?.disconnect();
    state?.stopAssets?.();
    if (state?.transcoding) q.rpc("preview_cancel", {slot:"preview-transcode"}).catch(() => {});
    if (state?.compat) q.rpc("preview_cancel", {slot:"preview-compat"}).catch(() => {});
    if (state?.player) {
      const player = state.player;
      if (activePlayer === player) activePlayer = null;
      player.pause();
      player.removeAttribute("src");
      player.load();
    }
    if (state && !state.released) release(state.data);
    container.replaceChildren();
  }

  function pausePlayback() {
    ++playbackEpoch;
    activePlayer?.pause();
    activePlayer = null;
  }

  function claimPlayback(player) {
    if (activePlayer === player) return;
    activePlayer?.pause();
    activePlayer = player;
  }

  function canPlayHere(container) {
    if (!container.isConnected || (container.closest("#preview") && q.searchOpen())) return false;
    const modal = Array.from(document.querySelectorAll("dialog:modal")).at(-1);
    return !modal || modal.contains(container);
  }

  function request(entry, page, expanded, slot, target) {
    pendingReads.get(target)?.cancel();
    if (!supports(entry)) return Promise.resolve(null);
    target.setAttribute("aria-busy", "true");
    return new Promise((resolve, reject) => {
      const job = { cancel: error => {
        q.rpc("preview_cancel", {slot}).catch(() => {});
        finish(null, error);
      } };
      pendingReads.set(target, job);
      const timer = setTimeout(() => {
        const error = new Error(t("预览超时，可重试或用默认程序打开。", "Preview timed out. Retry or open the file in its default app."));
        error.previewTimeout = true;
        job.cancel(error);
      }, 8000);
      function finish(data, error) {
        if (pendingReads.get(target) !== job) {
          release(data);
          return;
        }
        clearTimeout(timer);
        pendingReads.delete(target);
        target.removeAttribute("aria-busy");
        if (error) reject(error);
        else resolve(data);
      }
      q.rpc("preview", {
        path: entry.path, isDir: !!entry.isDir, page, expanded, slot,
        showHidden: !!q.state.prefs.showHidden,
        showProtected: !!q.state.prefs.showProtected
      }).then(data => finish(data), error => finish(null, error));
    });
  }

  function openEntry(value) {
    if (!value?.path) return;
    if (dialog.open && !close()) return;
    return q.open(value);
  }

  function controls(container, data, options) {
    const previous = iconButton("back", data.kind === "pdf" ? t("上一页", "Previous page") : t("上一个画面", "Previous frame"), () => options.onPage?.(data.page - 1));
    const next = iconButton("forward", data.kind === "pdf" ? t("下一页", "Next page") : t("下一个画面", "Next frame"), () => options.onPage?.(data.page + 1));
    previous.disabled = data.page < 1;
    next.disabled = data.page + 1 >= data.pageCount;
    const page = node("span", "preview-counter", (data.page + 1) + " / " + data.pageCount);
    page.setAttribute("role", "status");
    const strip = node("div", "preview-pages");
    strip.append(previous, page, next);
    container.append(strip);
  }

  function render(container, data, entry, options = {}) {
    clear(container);
    if (!data) return;
    const state = { data };
    context.set(container, state);
    switch (data.kind) {
      case "image":
      case "pdf":
        if (imageUri(data.uri)) {
          if (data.pageCount > 1 && options.onPage) controls(container, data, options);
          drawImage(container, data, entry, options.expanded);
          break;
        }
        container.append(note(t("无法载入图片。", "Could not load this image.")));
        break;
      case "audio":
      case "video":
        if (!mediaUri(data.uri)) {
          container.append(note(t("无法载入此媒体。", "Could not load this media file.")));
          break;
        }
        drawMedia(container, data, entry, options);
        break;
      case "text":
        drawText(container, data, entry, options);
        break;
      case "web":
        drawWeb(container, data, entry, options);
        break;
      case "folder":
        drawFolder(container, data, options);
        break;
      case "shortcut":
        drawShortcut(container, data);
        break;
      case "archive":
        drawArchive(container, data, entry, options);
        break;
      default:
        container.append(note(data.note || t("可用默认程序打开。", "Open this file in its default app.")));
        break;
    }
  }

  function drawImage(container, data, entry, expanded) {
    const viewport = node("div", expanded ? "preview-image-zone expanded" : "preview-image-zone");
    const img = node("img");
    img.src = data.uri;
    img.alt = entry?.name || "";
    img.draggable = false;
    viewport.append(img);
    container.append(viewport);
    let zoom = 1, x = 0, y = 0, drag;
    const size = data.width && data.height ? data.width + " × " + data.height : "";
    if (expanded) {
      const tools = node("div", "preview-controls preview-zoom");
      const gauge = node("span", "preview-counter", "100%");
      const paint = () => {
        const limitX = Math.max(0, (img.clientWidth * zoom - viewport.clientWidth) / 2);
        const limitY = Math.max(0, (img.clientHeight * zoom - viewport.clientHeight) / 2);
        x = Math.max(-limitX, Math.min(limitX, x));
        y = Math.max(-limitY, Math.min(limitY, y));
        img.style.transform = "translate(" + x + "px, " + y + "px) scale(" + zoom + ")";
        const ratio = img.clientWidth / (data.width || img.naturalWidth || img.clientWidth || 1);
        gauge.textContent = Math.round(zoom * ratio * 100) + "%";
        smaller.disabled = zoom <= .25;
        larger.disabled = zoom >= 6;
        viewport.classList.toggle("zoomed", limitX > 0 || limitY > 0);
      };
      const scale = (change, event) => {
        const target = Math.min(6, Math.max(.25, zoom * change));
        if (event) {
          const area = viewport.getBoundingClientRect();
          const px = event.clientX - area.left - area.width / 2;
          const py = event.clientY - area.top - area.height / 2;
          x = px - (px - x) * target / zoom;
          y = py - (py - y) * target / zoom;
        }
        zoom = target;
        paint();
      };
      const reset = () => { zoom = 1; x = 0; y = 0; paint(); };
      const smaller = iconButton("zoom-out", t("缩小", "Zoom out"), () => scale(1 / 1.25), t("缩小（−）", "Zoom out (−)"));
      const larger = iconButton("add", t("放大", "Zoom in"), () => scale(1.25), t("放大（+）", "Zoom in (+)"));
      const fit = button(t("适合窗口", "Fit to window"), reset);
      fit.title = t("适合窗口（0）", "Fit to window (0)");
      context.get(container).zoom = { smaller, larger, fit };
      const observer = new ResizeObserver(paint);
      observer.observe(viewport);
      context.get(container).observer = observer;
      img.addEventListener("load", paint, { once: true });
      viewport.title = t("滚轮缩放，双击放大或还原", "Scroll to zoom. Double-click to zoom in or reset.");
      viewport.addEventListener("wheel", event => {
        event.preventDefault();
        if (event.deltaY) scale(event.deltaY < 0 ? 1.15 : 1 / 1.15, event);
      }, { passive: false });
      viewport.addEventListener("dblclick", event => zoom === 1 ? scale(2, event) : reset());
      viewport.addEventListener("pointerdown", event => {
        if (zoom <= 1 || event.button !== 0) return;
        drag = { x: event.clientX - x, y: event.clientY - y };
        viewport.setPointerCapture(event.pointerId);
      });
      viewport.addEventListener("pointermove", event => {
        if (!drag) return;
        x = event.clientX - drag.x;
        y = event.clientY - drag.y;
        paint();
      });
      const stop = () => { drag = null; };
      viewport.addEventListener("pointerup", stop);
      viewport.addEventListener("lostpointercapture", stop);
      tools.append(smaller, gauge, larger, fit);
      if (size) tools.append(node("span", "preview-counter", size));
      container.append(tools);
    } else if (size) {
      container.append(note(size));
    }
    img.addEventListener("error", () => viewport.replaceChildren(note(t("无法解码此图像。", "Could not decode this image."))), { once: true });
  }

  function drawMedia(container, data, entry, options) {
    const player = node(data.kind, "preview-player");
    const session = context.get(container);
    session.player = player;
    player.controls = true;
    player.preload = "metadata";
    player.setAttribute("aria-label", t("播放 ", "Play ") + (entry?.name || t("媒体", "media")));
    player.addEventListener("play", () => {
      if (player.paused) return;
      if (context.get(container)?.player !== player || !canPlayHere(container)) {
        player.pause();
        return;
      }
      claimPlayback(player);
    });
    const playOnReady = options.playMedia !== false &&
      (q.state.prefs.autoPlay !== false || options.continuePlayback === true);
    async function prepare(start, play, status) {
      if (session.transcoding || context.get(container) !== session) return;
      session.transcoding = true;
      status.textContent = t("正在用 Windows 解码器准备预览…", "Preparing the preview with Windows codecs…");
      try {
        const next = await q.rpc("preview_transcode", { path: entry.path, start, slot: "preview-transcode" });
        if (!container.isConnected || context.get(container)?.data !== data) {
          release(next);
          return;
        }
        // A manually started clip should continue across Windows decoder
        // segments even when automatic playback of new files is off.
        render(container, next, entry, { ...options, playMedia: play, continuePlayback: !!data.segment && play });
      } catch (error) {
        if (context.get(container)?.data === data) status.textContent = error.message;
      } finally {
        session.transcoding = false;
      }
    }
    player.addEventListener("error", async () => {
      if (context.get(container)?.player !== player || !player.isConnected) return;
      const failure = note(t("当前系统的预览播放器无法解码此文件。", "The preview player cannot decode this file."));
      player.replaceWith(failure);
      if (activePlayer === player) activePlayer = null;
      session.released = true;
      release(data);
      if (data.canTranscode && options.expanded && entry?.path) {
        await prepare(0, playOnReady, failure);
      }
      if (!entry?.path || context.get(container)?.data !== data) return;
      if (options.expanded && data.canCompatPlay) {
        const compat = button(t("兼容预览", "Compatibility player"), async () => {
          compat.disabled = true;
          try {
            session.compat = true;
            await q.rpc("preview_compat", { path: entry.path, slot: "preview-compat" });
          } catch (error) {
            failure.textContent = error.message;
          } finally {
            compat.disabled = false;
          }
        });
        container.append(compat);
      } else if (!options.expanded) {
        container.append(button(t("用默认程序打开", "Open in default app"), () => openEntry(entry)));
      }
    }, { once: true });
    player.src = data.uri;
    container.append(player);
    if (playOnReady && canPlayHere(container)) {
      claimPlayback(player);
      player.play().catch(() => {
        if (activePlayer === player && player.paused) activePlayer = null;
      });
    }
    if (data.segment && entry?.path) {
      const { start, limit, total } = data.segment;
      const end = Math.min(start + limit, total);
      const tools = node("div", "preview-controls");
      const status = node("span", "preview-counter", time(start) + " – " + time(end) + " / " + time(total));
      status.setAttribute("role", "status");
      const previous = button(t("上一段", "Previous clip"), () => prepare(Math.max(0, start - limit), !player.paused, status));
      const next = button(t("下一段", "Next clip"), () => prepare(end, !player.paused, status));
      previous.disabled = start === 0;
      next.disabled = end >= total;
      tools.append(previous, status, next);
      container.append(tools);
      if (end < total) player.addEventListener("ended", () => prepare(end, true, status), { once: true });
    }
    if (data.note) container.append(note(data.note));
  }

  function time(seconds) {
    const minutes = Math.floor(seconds / 60), remain = String(seconds % 60).padStart(2, "0");
    return minutes + ":" + remain;
  }

  function drawFolder(container, data, options) {
    const list = node("ul", "preview-folder");
    for (const value of data.items || []) {
      const entry = typeof value === "string" ? { name: value } : value;
      const row = node("li");
      const glyph = node("span", "icon icon-" + (entry.isDir ? "folder" : "preview"));
      glyph.setAttribute("aria-hidden", "true");
      const label = entry.path
        ? button(entry.name, () => options.onItem ? options.onItem(entry) : openEntry(entry), "preview-folder-link")
        : node("span", "", entry.name);
      label.title = entry.name;
      row.append(glyph, label);
      if (!entry.isDir && options.expanded && entry.size !== undefined) row.append(node("span", "preview-counter", q.formatSize(entry.size)));
      list.append(row);
    }
    if (!list.childElementCount) container.append(note(t("该文件夹为空。", "This folder is empty.")));
    else container.append(list);
    if (data.more) container.append(note(t("另有更多项目。", "More items are available.")));
  }

  function drawArchive(container, data, entry, options) {
    const files = data.items || [];
    const browse = entry?.path && window.QingyuArchive?.isArchive(entry.path);
    if (browse) {
      const launch = button(t("浏览压缩包", "Browse archive"), () => {
        if (!close()) return;
        if (options.onArchive) options.onArchive(entry);
        else openEntry(entry);
      });
      launch.title = t("打开后按 Ctrl+F 搜索包内文件", "Press Ctrl+F in the archive to find files");
      container.append(launch);
    }
    if (files.length) {
      const list = node("ul", "preview-folder preview-archive-list");
      for (const name of files) {
        const row = node("li");
        if (browse) {
          const link = button(name, () => {
            if (close()) window.QingyuArchive.show(entry.path, q.otherPane()?.path, name);
          }, "preview-folder-link");
          link.title = name;
          row.append(link);
        } else row.textContent = name;
        list.append(row);
      }
      container.append(list);
    }
    if (data.count !== undefined) {
      const count = quantity(data.count, "entry");
      const shown = " · " + t("显示前 {n} 项", "Showing the first {n}", {n:files.length});
      container.append(note(count + (data.more ? shown : "")));
    }
    if (entry?.path && !browse) {
      container.append(button(t("用默认程序打开", "Open in default app"), () => openEntry(entry)));
    } else if (!files.length && (!browse || data.count === 0)) {
      container.append(note(t("此压缩包为空。", "This archive is empty.")));
    }
  }

  function drawShortcut(container, data) {
    if (!data.properties?.length) {
      container.append(note(t("此快捷方式未公开文件系统目标。", "This shortcut does not expose a target path.")));
      return;
    }
    const properties = node("dl", "preview-properties");
    for (const field of data.properties) {
      properties.append(node("dt", "", field.label), node("dd", "", field.text));
    }
    container.append(properties);
  }

  function drawText(container, data, entry, options) {
    const head = node("div", "preview-controls");
    const code = node("pre", "preview-source");
    code.tabIndex = 0;
    // Display and search use the same line endings and UTF-16 offsets. Editing
    // and copying still use the complete original text, never the display page.
    const text = (data.text ?? "").replace(/\r\n?/g, "\n");
    const starts = [0];
    let lines = 0, lastBreak = 0, pageStart = 0;
    for (let i = 0; i < text.length; i++) {
      if (text.charCodeAt(i) === 10) { lastBreak = i + 1; lines++; }
      if (lines < 2000 && i + 1 - pageStart < 96 * 1024) continue;
      let end = lines >= 2000 || lastBreak - pageStart >= 32 * 1024 ? lastBreak : i + 1;
      if (end < text.length && /[\uD800-\uDBFF]/.test(text[end - 1])) end--;
      if (end < text.length) starts.push(end);
      pageStart = end;
      lines = 0;
    }
    let page = 0, previous, next, counter;
    function show(index, through = 0) {
      page = index;
      const start = starts[index];
      // A result may straddle a page boundary. Include just the matching tail.
      const end = Math.max(through, starts[index + 1] ?? text.length);
      if (starts.length > 1) {
        previous.disabled = index === 0;
        next.disabled = index + 1 === starts.length;
        counter.textContent = (index + 1) + " / " + starts.length;
      }
      code.textContent = text.slice(start, end);
      code.scrollTop = code.scrollLeft = 0;
    }
    if (starts.length > 1) {
      const strip = node("div", "preview-pages");
      previous = iconButton("back", t("上一页", "Previous page"), () => show(page - 1));
      next = iconButton("forward", t("下一页", "Next page"), () => show(page + 1));
      counter = node("span", "preview-counter");
      counter.setAttribute("role", "status");
      strip.append(previous, counter, next);
      head.append(strip);
      show(0);
    } else if (!options.expanded) {
      code.textContent = text;
    } else {
      const rows = text.split("\n");
      const budget = { tokens: 2400 };
      for (let i = 0; i < rows.length; i++) {
        const line = node("span", "preview-line");
        line.dataset.number = String(i + 1);
        decorate(line, rows[i], entry, budget);
        if (i < rows.length - 1) line.append(document.createTextNode("\n"));
        code.append(line);
      }
    }
    if (options.expanded && options.find !== false) {
      const find = node("input", "preview-find");
      find.type = "search";
      find.maxLength = 2048;
      find.placeholder = t("查找正文", "Find in text");
      find.setAttribute("aria-label", find.placeholder);
      const hint = node("span", "preview-counter");
      hint.setAttribute("role", "status");
      let last = -1, haystack;
      // U+0130 normally lowercases to two code points and shifts every
      // following match. Keep the folded text aligned with the displayed text.
      const fold = value => value.replace(/\u0130/g, "I").toLowerCase();
      const go = (backward = false) => {
        const query = find.value;
        if (!query) { find.focus(); return; }
        haystack ??= fold(text);
        const needle = fold(query);
        let i = backward ? (last <= 0 ? -1 : haystack.lastIndexOf(needle, last - 1)) : haystack.indexOf(needle, last + 1);
        if (i === -1) i = backward ? haystack.lastIndexOf(needle) : haystack.indexOf(needle);
        if (i < 0) {
          hint.textContent = t("无匹配", "No matches");
          return;
        }
        hint.textContent = "";
        last = i;
        let index = 0;
        while (index + 1 < starts.length && starts[index + 1] <= i) index++;
        if (starts.length > 1 && (page !== index || i + query.length > (starts[index + 1] ?? text.length))) {
          show(index, i + query.length);
        }
        selectRange(code, i - starts[index], query.length);
      };
      find.addEventListener("input", () => { last = -1; hint.textContent = ""; });
      find.addEventListener("keydown", event => {
        if (event.key === "Enter" && !event.isComposing) { event.preventDefault(); go(event.shiftKey); }
      });
      const search = node("div", "preview-find-group");
      search.append(find, hint, iconButton("up", t("上一个匹配", "Previous match"), () => go(true), t("上一个匹配（Shift+Enter）", "Previous match (Shift+Enter)")),
        iconButton("down", t("下一个匹配", "Next match"), () => go(), t("下一个匹配（Enter）", "Next match (Enter)")));
      head.append(search);
      const wrap = button(t("自动换行", "Word wrap"), () => {
        const wrapped = !code.classList.toggle("unwrapped");
        wrap.setAttribute("aria-pressed", String(wrapped));
      });
      wrap.setAttribute("aria-pressed", "true");
      head.append(wrap);
    }
    if (options.expanded && data.canCopy && entry?.path) {
      head.append(button(t("复制全文", "Copy all text"), () => q.rpc("preview_copy_text", { path: entry.path })
        .then(() => notify(t("已复制全文", "All text copied"))).catch(error => notify(error.message, true))));
    }
    if (options.edit && data.editToken && entry?.path) {
      head.append(button(t("编辑", "Edit"), () => drawEditor(container, data, entry, options)));
    }
    if (head.childElementCount) container.append(head);
    container.append(code);
    if (data.encoding) {
      container.append(note(data.encoding + (data.truncated ? t(" · 仅显示开头", " · Showing the beginning only") : "")));
    }
  }

  function decorate(line, source, entry, budget) {
    if (!budget.tokens || source.length > 1024) {
      line.textContent = source;
      return;
    }
    const kind = entry?.name?.split(".").at(-1)?.toLowerCase();
    if (!kind || !/^(jsonc?|[jt]sx?|rs|cs|xml|html?|svg|py|sh|ps1|yaml|yml|toml|md)$/.test(kind)) {
      line.textContent = source;
      return;
    }
    const tokens = /("(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*')|((?:\/\/|#).*?$)|(\b(?:true|false|null|fn|let|const|if|return|new|class|pub|use|import|def)\b)|(\b\d+(?:\.\d+)?\b)/g;
    let cursor = 0;
    for (const match of source.matchAll(tokens)) {
      if (!budget.tokens) break;
      budget.tokens--;
      if (cursor < match.index) line.append(document.createTextNode(source.slice(cursor, match.index)));
      line.append(node("span", "preview-token-" + (match[1] ? "string" : match[2] ? "comment" : match[3] ? "keyword" : "number"), match[0]));
      cursor = match.index + match[0].length;
    }
    line.append(document.createTextNode(source.slice(cursor)));
  }

  function selectRange(root, offset, length) {
    const iterator = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    let current, absolute = 0, start, end;
    while ((current = iterator.nextNode())) {
      if (!start && absolute + current.length > offset) start = [current, offset - absolute];
      if (start && absolute + current.length >= offset + length) {
        end = [current, offset + length - absolute];
        break;
      }
      absolute += current.length;
    }
    if (!start || !end) return;
    const range = new Range();
    range.setStart(...start);
    range.setEnd(...end);
    const selection = window.getSelection();
    selection.removeAllRanges();
    selection.addRange(range);
    const found = range.getBoundingClientRect(), visible = root.getBoundingClientRect();
    if (found.top < visible.top || found.bottom > visible.bottom)
      root.scrollTop += found.top - visible.top - visible.height / 3;
    if (found.left < visible.left || found.right > visible.right)
      root.scrollLeft += found.left - visible.left - visible.width / 3;
  }

  function drawEditor(container, data, entry, options) {
    const field = node("textarea", "preview-editor");
    field.spellcheck = false;
    field.setAttribute("aria-label", t("编辑 ", "Edit ") + entry.name);
    field.value = data.text;
    const original = field.value;
    const head = node("div", "preview-controls");
    const message = note("");
    const revert = () => {
      editor = null;
      render(container, data, entry, options);
      dialog.focus({ preventScroll: true });
    };
    const save = button(t("保存修改", "Save changes"), async () => {
      save.disabled = discard.disabled = field.readOnly = true;
      message.textContent = t("正在保存…", "Saving…");
      try {
        await q.rpc("preview_save_text", { path: entry.path, token: data.editToken, value: field.value });
        editor = null;
        notify(t("已保存修改", "Changes saved"));
        if (options.reload) await options.reload();
        else revert();
      } catch (error) {
        message.textContent = error.message;
        field.focus();
      } finally {
        save.disabled = discard.disabled = field.readOnly = false;
      }
    }, "tool-button preview-save");
    save.title = t("保存修改（Ctrl+S）", "Save changes (Ctrl+S)");
    editor = { save, dirty: () => field.value !== original };
    const discard = button(t("放弃修改", "Discard changes"), revert);
    head.append(save, discard);
    container.replaceChildren(head, message, field);
    field.focus();
  }

  function drawWeb(container, data, entry, options) {
    const head = node("div", "preview-controls");
    const body = node("div", "preview-web-body");
    const source = button(t("查看源码", "View source"), () => toggle(true));
    const rendered = button(t("查看网页", "View page"), () => toggle(false));
    head.append(rendered, source);
    const owner = context.get(container);
    const slot = options.expanded ? "preview-assets-full" : "preview-assets-inline";
    let generation = 0;
    function toggle(code) {
      if (body.querySelector(".preview-editor")) {
        if (!canNavigate()) return;
        editor = null;
      }
      owner.stopAssets?.();
      source.setAttribute("aria-pressed", String(code));
      rendered.setAttribute("aria-pressed", String(!code));
      body.replaceChildren();
      const revision = ++generation;
      if (code) drawText(body, data, entry, options);
      else drawFrame(body, data, entry?.path, owner, slot).catch(() => {
        if (generation !== revision || !body.isConnected) return;
        rendered.disabled = true;
        toggle(true);
        body.prepend(note(t("页面内容过大或过于复杂，已切换到源码。", "This page is too large or complex to preview. Showing source.")));
      });
    }
    container.append(head, body);
    toggle(false);
  }

  function assetName(url, folder = "") {
    if (!url || url.length > 2048 || /^(?:[\/\\#]|[a-z][a-z0-9+.-]*:)/i.test(url)) return null;
    try {
      const pieces = decodeURIComponent(url.split(/[?#]/, 1)[0]).replaceAll("\\", "/").split("/");
      const segments = folder ? folder.split("/") : [];
      for (const part of pieces) {
        if (!part || part === ".") continue;
        if (part === "..") {
          if (!segments.length) return null;
          segments.pop();
        } else {
          if (part.includes(":") || part.includes("\0")) return null;
          segments.push(part);
        }
      }
      return segments.join("/") || null;
    } catch {
      return null;
    }
  }

  const cssUrls = /url\((?:\s*"([^"]*)"\s*|\s*'([^']*)'\s*|([^'"()]*))\)/gi;

  async function drawFrame(body, data, path, owner, slot) {
    const tooLarge = () => { throw new RangeError(); };
    const markup = data.text || "";
    if (data.truncated || markup.length > 512 * 1024) tooLarge();
    // Reject oversized markup before the browser allocates a DOM for it.
    let tags = 0;
    for (let i = markup.indexOf("<"); i >= 0; i = markup.indexOf("<", i + 1)) {
      if (++tags > 6000) tooLarge();
    }
    const inert = node("template");
    inert.innerHTML = markup;
    if (inert.content.querySelectorAll("*").length > 4000) tooLarge();
    // The native byte budget counts a file once. A data URI is serialized
    // again for every reference (including repeated CSS images).
    let remaining = 6 * 1024 * 1024 - markup.length;
    function reserve(units) {
      remaining -= units;
      if (remaining < 0) tooLarge();
    }
    const loading = note(t("正在读取网页预览…", "Loading web preview…"));
    body.append(loading);
    const assets = new Map();
    const fetch = async names => {
      const refs = [...new Set(names)].filter(value => value && !assets.has(value)).slice(0, 48);
      if (!path || !refs.length) return;
      if (!loading.isConnected) return;
      let stopped = false;
      const cancel = () => {
        stopped = true;
        q.rpc("preview_cancel", {slot}).catch(() => {});
      };
      owner.stopAssets = cancel;
      const data = await q.rpc("preview_assets", { path, refs, slot }).catch(() => ({}));
      if (owner.stopAssets === cancel) owner.stopAssets = null;
      if (stopped || !loading.isConnected) return;
      for (const name of refs) assets.set(name, data?.[name] || {});
    };
    const links = new Set(inert.content.querySelectorAll("link[rel~=stylesheet][href]"));
    if (links.size > 48) tooLarge();
    for (const unsafe of inert.content.querySelectorAll(
      "script,iframe,frame,frameset,object,embed,meta,base,link,form,input,textarea,button,select,applet,portal,template"
    )) if (!links.has(unsafe)) unsafe.remove();
    const iconAttrs = ["src", "poster", "background"];
    const names = Array.from(links, link => assetName(link.getAttribute("href")));
    for (const element of inert.content.querySelectorAll("*")) {
      for (const attr of element.attributes) {
        const name = attr.name.toLowerCase();
        if (iconAttrs.includes(name) || (["image", "feImage"].includes(element.localName) && /(?:^|:)href$/.test(name))) {
          if (names.length >= 2048) tooLarge();
          names.push(assetName(attr.value.trim()));
        }
      }
    }
    await fetch(names);
    if (!loading.isConnected) return;
    const cssParts = [];
    let cssUnits = 0;
    function addStyle(element, css, folder, attribute = false) {
      cssUnits += css.length;
      if (cssUnits > 1024 * 1024) tooLarge();
      reserve(css.length);
      cssParts.push({ element, css, folder, attribute });
    }
    for (const element of inert.content.querySelectorAll("style")) addStyle(element, element.textContent, "");
    for (const link of links) {
      const path = assetName(link.getAttribute("href"));
      const css = assets.get(path)?.css;
      if (typeof css === "string") {
        const element = node("style");
        addStyle(element, css, path.includes("/") ? path.slice(0, path.lastIndexOf("/")) : "");
        link.replaceWith(element);
      } else link.remove();
    }
    for (const element of inert.content.querySelectorAll("[style]")) {
      addStyle(element, element.getAttribute("style"), "", true);
    }
    const cssAssets = [];
    for (const part of cssParts) {
      for (const match of part.css.matchAll(cssUrls)) {
        if (cssAssets.length >= 2048) tooLarge();
        cssAssets.push(assetName((match[1] ?? match[2] ?? match[3]).trim(), part.folder));
      }
    }
    await fetch(cssAssets);
    if (!loading.isConnected) return;
    for (const part of cssParts) {
      const css = part.css.replace(cssUrls, (whole, double, single, unquoted) => {
        const value = (double ?? single ?? unquoted).trim();
        if (value.startsWith("data:") || value.startsWith("#")) return whole;
        const asset = assets.get(assetName(value, part.folder))?.uri;
        if (!asset) return "none";
        reserve(asset.length);
        return 'url("' + asset + '")';
      }).replace(/<\/style/gi, "\\3c /style");
      if (part.attribute) part.element.setAttribute("style", css);
      else part.element.textContent = css;
    }
    for (const element of inert.content.querySelectorAll("*")) {
      for (const attr of [...element.attributes]) {
        const name = attr.name.toLowerCase(), value = attr.value.trim();
        const embed = iconAttrs.includes(name) || (["image", "feImage"].includes(element.localName) && /(?:^|:)href$/.test(name));
        if (embed) {
          const safeImage = /^data:image\/(?:png|jpeg|gif|webp|bmp|avif|svg\+xml);base64,/i;
          if (safeImage.test(value)) continue;
          const asset = assets.get(assetName(value))?.uri;
          if (safeImage.test(asset || "")) {
            reserve(asset.length);
            element.setAttribute(attr.name, asset);
          } else element.removeAttribute(attr.name);
          continue;
        }
        if (name.startsWith("on") || ["is", "target", "download", "srcdoc", "srcset", "ping", "action", "formaction"].includes(name)
          || ((name === "href" || name === "xlink:href") && !value.startsWith("#"))) {
          element.removeAttribute(attr.name);
        }
      }
    }
    const sheet = data.webType === "svg"
      ? "<style>html,body{margin:0;width:100%;height:100%}body>svg{display:block;width:100vw;height:100vh}</style>"
      : "<style>html{color-scheme:light}body{margin:12px}img,svg,video{max-width:100%}</style>";
    const frame = node("iframe", "preview-web-frame");
    frame.title = data.webType === "svg" ? t("SVG 图像预览", "SVG preview") : t("网页预览", "Web preview");
    frame.setAttribute("sandbox", "");
    frame.referrerPolicy = "no-referrer";
    const documentText = inert.innerHTML;
    if (documentText.length > 6 * 1024 * 1024) tooLarge();
    frame.srcdoc = "<!doctype html><meta charset=utf-8><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src data:; font-src data:; style-src 'unsafe-inline'; form-action 'none'; base-uri 'none'\">" + sheet + documentText;
    loading.replaceWith(frame);
  }

  const dialog = node("dialog", "quick-look");
  dialog.id = "quickLook";
  dialog.setAttribute("aria-labelledby", "quickLookTitle");
  const header = node("header", "quick-look-header");
  const navigation = node("div", "quick-look-navigation");
  const previous = iconButton("back", "", () => step(-1));
  const position = node("span", "preview-counter");
  const next = iconButton("forward", "", () => step(1));
  const back = iconButton("back", "", goBack);
  navigation.append(previous, position, next);
  const legend = node("div", "quick-look-legend");
  const title = node("h2", "quick-look-title");
  title.id = "quickLookTitle";
  title.setAttribute("aria-live", "polite");
  const details = node("div", "quick-look-meta");
  legend.append(title, details);
  const actions = node("div", "quick-look-actions");
  const location = iconButton("copy", "", () => {
    if (item?.path) q.rpc("copy_text", { text: item.path }).then(() => notify(t("已复制路径", "Path copied"))).catch(error => notify(error.message, true));
  });
  location.className = "tool-button copy-preview-path";
  const copyLabel = node("span");
  location.append(copyLabel);
  const open = button("", () => openEntry(item));
  const dismiss = iconButton("close", "", () => close());
  dismiss.classList.add("quick-look-close");
  actions.append(location, open, dismiss);
  header.append(back, navigation, legend, actions);
  const body = node("div", "quick-look-body");
  const feedback = node("div", "quick-look-feedback");
  feedback.setAttribute("role", "status");
  feedback.hidden = true;
  dialog.append(header, body, feedback);
  document.body.append(dialog);

  function localizeHeader() {
    copyLabel.textContent = t("复制路径", "Copy path");
    open.textContent = t("打开", "Open");
    for (const [control, label, shortcut] of [
      [previous, t("上一个项目", "Previous item"), "←"],
      [next, t("下一个项目", "Next item"), "→"],
      [back, t("返回上层预览", "Back to parent preview"), "Alt+←"],
      [location, copyLabel.textContent, "Ctrl+Shift+C"],
      [open, open.textContent, "Enter"],
      [dismiss, t("关闭快速预览", "Close Quick Look"), "Esc"]
    ]) {
      control.setAttribute("aria-label", label);
      control.title = label + " (" + shortcut + ")";
    }
  }
  localizeHeader();
  onChange(localizeHeader);

  async function load(page = 0) {
    const current = ++epoch;
    lastData = null;
    if (body.contains(document.activeElement)) dialog.focus({ preventScroll: true });
    clear(body);
    body.scrollTop = 0;
    if (!supports(item)) {
      info(body, item);
      return;
    }
    const pending = note(t("正在读取预览…", "Loading preview…"));
    pending.classList.add("quick-look-pending");
    body.append(pending);
    try {
      const data = await request(item, page, true, "quick-look", body);
      if (current !== epoch || !dialog.open) {
        release(data);
        return;
      }
      if (!data) { info(body, item); return; }
      lastData = data;
      render(body, data, item, { expanded: true, edit: true, reload: () => load(), onPage: load,
        onItem: entry => {
          trail.push({ item, options: modalOptions, scroll: body.scrollTop });
          show(entry, { nested: true });
        }, ...modalOptions });
    } catch (error) {
      if (current === epoch) failure(body, error, () => load(page));
    } finally {
      if (current === epoch) body.removeAttribute("aria-busy");
    }
  }

  function canNavigate() {
    if (!editor) return true;
    if (editor.save.disabled) notify(t("正在保存，请稍候。", "Saving changes. Please wait."));
    else if (editor.dirty()) notify(t("请先保存或放弃文本修改。", "Save or discard your changes first."), true);
    else return true;
    return false;
  }

  async function goBack() {
    if (!trail.length || !canNavigate()) return;
    const parent = trail.pop();
    const restoring = show(parent.item, parent.options);
    const requestId = epoch;
    await restoring;
    if (requestId === epoch) body.scrollTop = parent.scroll;
  }

  function updateNavigation() {
    const pane = q.searchOpen() ? q.searchPane : q.activePane();
    const total = pane?.kind === "search" ? pane.items.length : pane?.total;
    const cursor = pane?.cursor;
    back.hidden = !trail.length;
    navigation.hidden = !!modalOptions?.nested || !(total > 1 && cursor >= 0);
    if (navigation.hidden) return;
    previous.disabled = cursor <= 0;
    next.disabled = cursor >= total - 1;
    position.textContent = (cursor + 1) + " / " + total;
    position.title = pane.kind === "search" ? t("当前页中的位置", "Position on this page") : t("当前文件夹中的位置", "Position in this folder");
  }

  async function step(delta) {
    if (stepping || modalOptions?.nested || !canNavigate()) return;
    if (navigation.hidden || (delta < 0 ? previous.disabled : next.disabled)) return;
    const current = epoch;
    stepping = true;
    try {
      await q.moveSelection(delta);
      if (current !== epoch || !dialog.open) return;
      const adjacent = q.selection()[0];
      if (adjacent?.path && adjacent.path !== item.path) show(adjacent);
      else updateNavigation();
    } catch(error) {
      notify(error.message, true);
    } finally {
      stepping = false;
    }
  }

  async function show(entry, options = {}) {
    if (!entry?.path || !canNavigate()) return;
    if (!dialog.open && !supports(entry)) {
      const size = Number.isFinite(entry.size) ? q.formatSize(entry.size) + " · " : "";
      notify(size + t("无内容预览，按 Alt+Enter 查看属性。", "No content preview. Press Alt+Enter for properties."));
      return;
    }
    editor = null;
    feedback.hidden = true;
    if (!options.nested) trail.length = 0;
    item = { ...entry, name: entry.name || q.basename(entry.path) };
    modalOptions = options;
    title.textContent = item.name;
    title.title = item.path;
    details.textContent = [item.isDir ? t("文件夹", "Folder") : "",
      Number.isFinite(item.size) && !item.isDir ? q.formatSize(item.size) : "",
      q.parentOf(item.path) || ""].filter(Boolean).join(" · ");
    details.title = item.path;
    updateNavigation();
    if (!dialog.open) {
      pausePlayback();
      dialog.showModal();
    }
    dialog.focus({ preventScroll: true });
    return load();
  }

  function close() {
    if (!dialog.open) return true;
    if (!canNavigate()) return false;
    editor = null;
    trail.length = 0;
    clearTimeout(feedbackTimer);
    feedback.hidden = true;
    epoch++;
    clear(body);
    dialog.close();
    item = lastData = modalOptions = null;
    return true;
  }

  dialog.addEventListener("cancel", event => { event.preventDefault(); close(); });
  dialog.addEventListener("keydown", event => {
    if (event.defaultPrevented || event.isComposing) return;
    const writing = /^(TEXTAREA|INPUT|SELECT)$/.test(event.target.tagName);
    const media = /^(AUDIO|VIDEO)$/.test(event.target.tagName);
    const key = event.key, ctrl = event.ctrlKey || event.metaKey;
    if (key === "Escape") {
      event.preventDefault();
      if (event.target.matches(".preview-find")) dialog.focus({ preventScroll: true });
      else close();
      return;
    }
    if (ctrl) {
      const find = body.querySelector(".preview-find");
      if (key.toLowerCase() === "f" && find) {
        event.preventDefault();
        find.focus();
        find.select();
      } else if (key.toLowerCase() === "s" && editor) {
        event.preventDefault();
        if (!event.repeat) editor.save.click();
      } else if (key.toLowerCase() === "c" && event.shiftKey && !writing) {
        event.preventDefault();
        location.click();
      }
      return;
    }
    if (writing || media) return;
    if ((key === "Backspace" || (event.altKey && key === "ArrowLeft")) && trail.length) {
      event.preventDefault();
      if (!event.repeat) goBack();
      return;
    }
    if (event.altKey) return;
    if ([" ", "Enter"].includes(key) && !event.target.closest("button")) {
      event.preventDefault();
      if (event.repeat) return;
      if (key === " ") close();
      else openEntry(item);
    } else if (["PageUp", "PageDown"].includes(key) && lastData?.pageCount > 1) {
      event.preventDefault();
      const target = lastData.page + (key === "PageDown" ? 1 : -1);
      if (target >= 0 && target < lastData.pageCount) load(target);
    } else if (["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"].includes(key) && !modalOptions?.nested) {
      if (event.target.matches(".preview-source") && ["ArrowUp", "ArrowDown"].includes(key)) return;
      event.preventDefault();
      step(["ArrowUp", "ArrowLeft"].includes(key) ? -1 : 1);
    } else if (["-", "+", "=", "0"].includes(key)) {
      const zoom = context.get(body)?.zoom;
      if (!zoom) return;
      event.preventDefault();
      const control = key === "-" ? zoom.smaller : key === "0" ? zoom.fit : zoom.larger;
      control.click();
    }
  });

  window.QingyuPreview = { configure, supports, info, failure, render, request, release, clear, show, close, pausePlayback,
    playbackEpoch: () => playbackEpoch, isOpen: () => dialog.open };
})();
