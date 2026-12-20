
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
    state?.picture?.dispose();
    state?.office?.dispose();
    state?.stopAssets?.();
    if (state?.transcoding) q.rpc("preview_cancel", {slot:"preview-transcode"}).catch(() => {});
    if (state?.compat) q.rpc("preview_cancel", {slot:"preview-compat"}).catch(() => {});
    if (state?.locating) q.rpc("preview_cancel", {slot:state.locating}).catch(() => {});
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
        path: entry.path, isDir: !!entry.isDir, page: page || window.FileSkiffPDF.pageFor(entry), expanded, slot,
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
      case "slides":
        state.office = window.FileSkiffSlides.mount(container,data,entry,options,notify);
        break;
      case "word":
      case "sheet":
        state.office = window.FileSkiffOffice.mount(container,data,entry,options,notify);
        break;
      case "image":
      case "pdf":
        if (imageUri(data.uri)) {
          if (data.kind === "pdf" && data.pdfStamp && entry?.path) {
            state.picture = window.FileSkiffPDF.mount(container, data, entry, !!options.expanded);
            break;
          }
          if (data.pageCount > 1 && options.onPage) controls(container, data, options);
          state.picture = window.FileSkiffPicture.mount(container, data, entry, options.expanded, notify);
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
        drawShortcut(container, data, entry);
        break;
      case "archive":
        drawArchive(container, data, entry, options);
        break;
      default:
        container.append(note(data.note || t("可用默认程序打开。", "Open this file in its default app.")));
        break;
    }
  }

  function drawMedia(container, data, entry, options) {
    const player = node(data.kind, "preview-player");
    const toolbar = mediaTools(player, data.segment, options.rate);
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
        render(container, next, entry, { ...options, playMedia: play, rate: player.playbackRate, continuePlayback: !!data.segment && play });
      } catch (error) {
        if (context.get(container)?.data === data) status.textContent = error.message;
      } finally {
        session.transcoding = false;
      }
    }
    player.addEventListener("error", async () => {
      if (context.get(container)?.player !== player || !player.isConnected) return;
      const failure = note(t("当前系统的预览播放器无法解码此文件。", "The preview player cannot decode this file."));
      toolbar.remove();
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
    container.append(player, toolbar);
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

  function mediaTools(player, segment, initialRate = 1) {
    const tools = node("div", "preview-controls media-tools");
    const speed = node("select");
    speed.title = t("播放速度", "Playback speed");
    speed.setAttribute("aria-label", speed.title);
    for (const rate of [0.5, 0.75, 1, 1.25, 1.5, 1.75, 2]) {
      speed.add(new Option(rate + "×", String(rate), false, rate === initialRate));
    }
    player.defaultPlaybackRate = initialRate;
    speed.addEventListener("change", () => { player.playbackRate = Number(speed.value); });
    player.addEventListener("ratechange", () => { speed.value = String(player.playbackRate); });
    const seek = seconds => {
      if (!Number.isFinite(player.duration)) return;
      player.currentTime = Math.max(0, Math.min(player.duration, player.currentTime + seconds));
    };
    const back = iconButton("media-back", t("后退 10 秒", "Back 10 seconds"), () => seek(-10));
    const forward = iconButton("media-forward", t("前进 10 秒", "Forward 10 seconds"), () => seek(10));
    const repeat = iconButton("media-repeat", t("循环播放", "Loop playback"), () => {
      player.loop = !player.loop;
      repeat.setAttribute("aria-pressed", String(player.loop));
    });
    repeat.setAttribute("aria-pressed", "false");
    const timestamp = copyControl(t("复制当前时间点", "Copy current timestamp"), () => {
      const value = Math.floor(player.currentTime + (segment?.start || 0));
      return [Math.floor(value/3600),Math.floor(value/60)%60,value%60].map(n=>String(n).padStart(2,"0")).join(":");
    });
    back.disabled = forward.disabled = timestamp.disabled = true;
    player.addEventListener("loadedmetadata", () => {
      timestamp.disabled = false;
      back.disabled = forward.disabled = !Number.isFinite(player.duration);
    });
    tools.append(back, forward, speed);
    if (!segment) tools.append(repeat);
    tools.append(timestamp);
    return tools;
  }

  function time(seconds) {
    const minutes = Math.floor(seconds / 60), remain = String(seconds % 60).padStart(2, "0");
    return minutes + ":" + remain;
  }

  function drawFolder(container, data, options) {
    const entries = (data.items || []).map(row => typeof row === "string" ? {name:row} : row);
    if (!entries.length) {
      container.append(note(t("该文件夹为空。", "This folder is empty.")));
      return;
    }
    const tools = node("div", "folder-tools");
    const count = node("span", "preview-counter");
    // Keep folders cheap to preview: only request shell icons near the viewport.
    const session = context.get(container);
    const observer = session.observer = new IntersectionObserver(changes => {
      if (context.get(container) !== session) return;
      for (const change of changes) {
        if (!change.isIntersecting) continue;
        const row = change.target;
        observer.unobserve(row);
        row.firstElementChild.replaceWith(q.fileIcon(entries[Number(row.dataset.row)]));
      }
      q.scheduleIcons();
    }, {rootMargin: "48px 0px"});
    count.setAttribute("role", "status");
    const list = node("ul", "preview-folder folder-contents");
    const shown = () => entries.filter((_, index) => !list.children[index].hidden);
    const copyNames = copyControl(t("复制预览中的名称列表", "Copy visible names"), () => shown().map(row => row.name).join("\r\n"));
    tools.append(count);
    const filter = node("input", "preview-folder-filter");
    if (entries.length > 7) {
      filter.type = "search";
      filter.value = options.folderFilter || "";
      filter.placeholder = t("筛选预览项", "Filter preview");
      filter.setAttribute("aria-label", filter.placeholder);
      filter.addEventListener("input", update);
      filter.addEventListener("keydown", event => {
        if (event.key === "Escape" && filter.value) {
          event.preventDefault();
          filter.value = "";
          update();
        }
      });
      tools.append(filter);
    }
    tools.append(copyNames);
    for (const entry of entries) {
      const row = node("li");
      const glyph = node("span", "icon icon-" + (entry.isDir ? "folder" : "preview"));
      glyph.setAttribute("aria-hidden", "true");
      const label = entry.path
        ? button(entry.name, () => options.onItem ? options.onItem(entry) : openEntry(entry), "preview-folder-link")
        : node("span", "", entry.name);
      label.title = entry.name;
      row.append(glyph, label);
      if (!entry.isDir && entry.size !== undefined) row.append(node("span", "preview-counter", q.formatSize(entry.size)));
      if (entry.path) {
        const actions = node("div", "folder-item-actions");
        const locate = iconButton("shortcut-locate", t("在新标签页中定位目标", "Show target in a new tab"), async () => {
          if (dialog.open && !close()) return;
          try { await q.locateSearchItem({path:entry.path,reveal:true}, true); }
          catch (error) { notify(error.message, true); }
        });
        actions.append(copyControl(t("复制路径", "Copy path"), () => entry.path), locate);
        row.append(actions);
      }
      row.dataset.row = String(list.childElementCount);
      list.append(row);
      if (entry.path) observer.observe(row);
    }
    function update() {
      const term = filter.value.trim().toLowerCase();
      entries.forEach((entry, i) => {list.children[i].hidden = !entry.name.toLowerCase().includes(term);});
      const n = shown().length;
      count.textContent = term ? n + " / " + entries.length : quantity(n);
      copyNames.disabled = n === 0;
    }
    update();
    container.append(tools, list);
    if (data.more) tools.after(note(t("仅显示前 {n} 项", "Showing only the first {n} items", {n:entries.length})));
  }

  function drawArchive(container, data, entry, options) {
    const files = data.items || [];
    const browse = entry?.path && !document.documentElement.hasAttribute("data-desktop-look") && window.QingyuArchive?.isArchive(entry.path);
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
      const tools = node("div", "folder-tools");
      const summary = quantity(data.count ?? files.length, "entry") + (data.more ? " · " + t("显示前 {n} 项", "Showing the first {n}", {n:files.length}) : "");
      tools.append(node("span","preview-counter",summary), copyControl(t("复制预览中的名称列表", "Copy visible names"), () => files.join("\r\n")));
      container.append(tools);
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
    if (!files.length && data.count) container.append(note(quantity(data.count, "entry")));
    if (entry?.path && !browse) {
      container.append(button(t("用默认程序打开", "Open in default app"), () => openEntry(entry)));
    } else if (!files.length && (!browse || data.count === 0)) {
      container.append(note(t("此压缩包为空。", "This archive is empty.")));
    }
  }

  function copyControl(label, getText) {
    let reset;
    const copy = iconButton("copy", label, async () => {
      if (copy.disabled) return;
      clearTimeout(reset);
      copy.disabled = true;
      try {
        const text = getText();
        if (!text) return;
        await q.rpc("copy_text", {text});
        if (!copy.isConnected) return;
        copy.classList.add("copied");
        copy.title = t("已复制", "Copied");
        reset = setTimeout(() => {
          copy.classList.remove("copied");
          copy.title = label;
        }, 1600);
      } catch (error) {
        if (copy.isConnected) notify(error.message, true);
      } finally { copy.disabled = false; }
    });
    copy.classList.add("preview-copy");
    return copy;
  }

  function targetButton(container, entry, field) {
    const session = context.get(container);
    const working = field.kind === "working";
    const label = working ? t("打开起始目录", "Open working directory") : t("定位目标", "Show target in folder");
    const hint = working ? label : t("在新标签页中定位目标", "Show target in a new tab");
    const locate = iconButton(working ? "folder" : "shortcut-locate", label, async () => {
      const expanded = dialog.open;
      const current = () => locate.isConnected && context.get(container) === session &&
        dialog.open === expanded && !document.querySelector("dialog:modal:not(.quick-look)");
      if (!current() || session.locating) return;
      const slot = expanded ? "shortcut-full" : "shortcut-inline";
      session.locating = slot;
      locate.disabled = true;
      locate.setAttribute("aria-busy", "true");
      try {
        const destination = await q.rpc("shortcut_location", {
          path: entry.path, expected: field.text, working, slot
        });
        if (!destination || !current()) return;
        session.locating = null;
        if (expanded && !close()) return;
        if (destination.target) {
          await q.locateSearchItem({path: destination.target, reveal: true}, true);
        } else if (q.addTab(destination.folder)) {
          // Working directories and drive roots open directly.
          q.closeSearch();
        }
      } catch (error) {
        if (current()) notify(error.message, true);
      } finally {
        session.locating = null;
        locate.disabled = false;
        locate.removeAttribute("aria-busy");
      }
    }, hint);
    locate.classList.add(working ? "shortcut-working" : "shortcut-locate");
    return locate;
  }

  function drawShortcut(container, data, entry) {
    const properties = node("dl", "preview-properties shortcut-properties");
    const labels = {
      target: t("复制目标路径", "Copy target path"),
      arguments: t("复制参数", "Copy arguments"),
      working: t("复制起始目录", "Copy working directory"),
      description: t("复制说明", "Copy description"),
    };
    const fields = data.properties || [];
    if (!fields.some(field => field.kind === "target")) {
      container.append(note(t("此快捷方式未公开文件系统目标。", "This shortcut does not expose a target path.")));
    }
    for (const field of fields) {
      const title = node("dt", "", field.label);
      const value = node("dd", "shortcut-value");
      value.dataset.field = field.kind;
      const text = node("span", "", field.text);
      text.dir = "ltr";
      if (field.kind === "target") {
        const last = field.text.lastIndexOf("\\") + 1;
        if (last && last < field.text.length) {
          const name = node("bdi", "shortcut-name", field.text.slice(last));
          text.replaceChildren(field.text.slice(0, last), node("wbr"), name);
        }
      }
      value.append(text, copyControl(labels[field.kind], () => field.text));
      if (field.canLocate && entry?.path) {
        if (field.kind === "target") value.classList.add("shortcut-target");
        value.append(targetButton(container, entry, field));
      }
      properties.append(title, value);
    }
    if (properties.childElementCount) container.append(properties);
  }

  function drawText(container, data, entry, options) {
    const head = node("div", "preview-controls text-tools");
    const code = node("pre", "preview-source");
    code.tabIndex = 0;
    // Display and search use the same line endings and UTF-16 offsets. Editing
    // and copying still use the complete original text, never the display page.
    const text = (data.text ?? "").replace(/\r\n?/g, "\n");
    const starts = [0];
    let lines = 0, lastBreak = 0, pageStart = 0, totalLines = text ? 1 : 0;
    for (let i = 0; i < text.length; i++) {
      if (text.charCodeAt(i) === 10) { lastBreak = i + 1; lines++; totalLines++; }
      if (lines < 2000 && i + 1 - pageStart < 96 * 1024) continue;
      let end = lines >= 2000 || lastBreak - pageStart >= 32 * 1024 ? lastBreak : i + 1;
      if (end < text.length && /[\uD800-\uDBFF]/.test(text[end - 1])) end--;
      if (end < text.length) starts.push(end);
      pageStart = end;
      lines = 0;
    }
    const lineCount = totalLines === 1 ? t("1 行", "1 line") : t("{n} 行", "{n} lines", {n:totalLines.toLocaleString(document.documentElement.lang)});
    const summary = [data.encoding, lineCount].filter(Boolean).join(" · ");
    const details = summary + (data.truncated ? t(" · 仅显示开头", " · Showing the beginning only") : "");
    const meta = node("span", "text-info", details);
    meta.title = details;
    head.append(meta);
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
    const tools = node("div", "text-actions");
    const search = node("div", "preview-find-group text-search");
    search.hidden = true;
    const selectedText = () => {
      const sel = window.getSelection();
      if (!sel?.rangeCount || sel.isCollapsed || !code.contains(sel.anchorNode) || !code.contains(sel.focusNode)) return "";
      // Use the source text nodes, excluding CSS line numbers and block separators.
      return sel.getRangeAt(0).toString();
    };
    code.addEventListener("copy", event => {
      const selected = selectedText();
      if (!selected || !event.clipboardData) return;
      event.clipboardData.setData("text/plain", selected);
      event.preventDefault();
    });
    code.addEventListener("keydown", event => {
      if (event.isComposing || event.altKey || !(event.ctrlKey || event.metaKey)) return;
      if (event.key.toLowerCase() === "a") {
        event.preventDefault();
        window.getSelection().selectAllChildren(code);
      }
    });
    if (options.find !== false) {
      const find = node("input", "preview-find");
      find.type = "search";
      find.maxLength = 2048;
      find.placeholder = t("查找正文", "Find in text");
      find.setAttribute("aria-label", find.placeholder);
      const hint = node("span", "preview-counter");
      hint.setAttribute("role", "status");
      let last = -1, haystack, timer;
      const openFind = open => {
        clearTimeout(timer);
        search.hidden = !open;
        toggle.setAttribute("aria-expanded", String(open));
        if (open) {
          find.focus({preventScroll:true});
          find.select();
        } else code.focus({preventScroll:true});
      };
      const toggle = iconButton("search", find.placeholder, () => openFind(search.hidden), find.placeholder + " (Ctrl+F)");
      toggle.dataset.text = "find";
      toggle.setAttribute("aria-expanded", "false");
      toggle.setAttribute("aria-keyshortcuts", "Control+F");
      tools.append(toggle);
      // U+0130 normally lowercases to two code points and shifts every
      // following match. Keep the folded text aligned with the displayed text.
      const fold = value => value.replace(/\u0130/g, "I").toLowerCase();
      const go = (backward = false) => {
        clearTimeout(timer);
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
      find.addEventListener("input", event => {
        clearTimeout(timer);
        last = -1;
        hint.textContent = "";
        if (find.value && !event.isComposing) timer = setTimeout(() => {
          if (find.isConnected && document.activeElement === find) go();
        }, 150);
      });
      const key = event => {
        if (event.isComposing || event.altKey) return;
        if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "f") {
          event.preventDefault();
          openFind(true);
        } else if (event.key === "Escape" && !search.hidden) {
          event.preventDefault();
          openFind(false);
        } else if ((event.key === "Enter" && event.target === find) || event.key === "F3") {
          event.preventDefault();
          if (search.hidden) openFind(true);
          go(event.shiftKey);
        }
      };
      for (const element of [head, search, code]) element.addEventListener("keydown", key);
      search.append(find, hint, iconButton("up", t("上一个匹配", "Previous match"), () => go(true), t("上一个匹配（Shift+Enter）", "Previous match (Shift+Enter)")),
        iconButton("down", t("下一个匹配", "Next match"), () => go(), t("下一个匹配（Enter）", "Next match (Enter)")),
        iconButton("close", t("关闭查找", "Close find"), () => openFind(false)));
    }
    const wrap = iconButton("text-wrap", t("自动换行", "Word wrap"), () => {
      const wrapped = !code.classList.toggle("unwrapped");
      wrap.setAttribute("aria-pressed", String(wrapped));
    });
    wrap.dataset.text = "wrap";
    wrap.setAttribute("aria-pressed", "true");
    tools.append(wrap);
    // Only the explicit full-reader action may fetch more data than is on hand.
    const canReadAll = Boolean(options.expanded && data.canCopy && entry?.path &&
      (!Number.isFinite(entry.size) || entry.size <= 32 * 1024 * 1024));
    const previewOnly = data.truncated && !canReadAll;
    const caption = previewOnly ? t("复制预览内容", "Copy preview text") : t("复制全文", "Copy all text");
    const title = previewOnly ? t("复制预览或选中的内容", "Copy preview text or the selection")
      : t("复制全文或选中的内容", "Copy all text or the selection");
    const copy = iconButton("copy", caption, async () => {
      const selected = selectedText();
      copy.disabled = true;
      try {
        if (!selected && data.truncated && canReadAll) await q.rpc("preview_copy_text", {path:entry.path});
        else await q.rpc("copy_text", {text:selected || data.text});
        if (copy.isConnected) notify(selected || previewOnly ? t("已复制", "Copied") : t("已复制全文", "All text copied"));
      } catch (error) {
        if (copy.isConnected) notify(error.message, true);
      } finally { copy.disabled = false; }
    }, title);
    copy.dataset.text = "copy";
    copy.disabled = !text;
    copy.addEventListener("mousedown", event => event.preventDefault());
    const labelCopy = () => {
      const label = selectedText() ? t("复制选中正文", "Copy selected text") : caption;
      copy.setAttribute("aria-label", label);
      copy.title = label === caption ? title : label;
    };
    copy.addEventListener("mouseenter", labelCopy);
    copy.addEventListener("focus", labelCopy);
    tools.append(copy);
    head.append(tools);
    if (options.edit && data.editToken && entry?.path) {
      head.append(button(t("编辑", "Edit"), () => drawEditor(container, data, entry, options)));
    }
    container.append(head, search, code);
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

  let deferredInline;
  dialog.addEventListener("close", () => {
    if (dialog.open) return;
    const run = deferredInline;
    deferredInline = null;
    run?.();
  });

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

  let stepTimer, lastStepAt = -Infinity;
  function load(page = 0, rapid = false) {
    clearTimeout(stepTimer);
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
    if (!rapid) return readPage(page, current);
    // Update the selection and title on every key, but coalesce bursts before
    // launching another decoder. Opening and the first step stay immediate.
    stepTimer = setTimeout(() => {
      if (current === epoch && dialog.open) readPage(page, current);
    }, 48);
  }

  async function readPage(page, current) {
    try {
      const data = await request(item, page, true, "quick-look", body);
      if (current !== epoch || !dialog.open) {
        release(data);
        return;
      }
      if (!data) { info(body, item); return; }
      lastData = data;
      render(body, data, item, { expanded: true, edit: !document.documentElement.hasAttribute("data-desktop-look"), reload: () => load(), onPage: load,
        onItem: entry => {
          const folderFilter = body.querySelector(".preview-folder-filter")?.value;
          trail.push({ item, options: {...modalOptions, folderFilter}, scroll: body.scrollTop });
          show(entry, { nested: true });
        }, ...modalOptions });
      return current === epoch && dialog.open;
    } catch (error) {
      if (current === epoch) failure(body, error, () => load(page));
      return false;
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
      if (adjacent?.path && adjacent.path !== item.path) {
        const now = performance.now();
        const rapid = now - lastStepAt < 90;
        lastStepAt = now;
        show(adjacent, {}, rapid);
      } else updateNavigation();
    } catch(error) {
      notify(error.message, true);
    } finally {
      stepping = false;
    }
  }

  async function show(entry, options = {}, rapid = false) {
    if (!entry?.path || !canNavigate()) return;
    if (!dialog.open && !options.nested && !supports(entry) && !document.documentElement.hasAttribute("data-desktop-look")) {
      const size = Number.isFinite(entry.size) ? q.formatSize(entry.size) + " · " : "";
      notify(size + t("无内容预览，按 Alt+Enter 查看属性。", "No content preview. Press Alt+Enter for properties."));
      return;
    }
    editor = null;
    feedback.hidden = true;
    if (!options.nested) trail.length = 0;
    item = { ...entry, name: entry.name || q.basename(entry.path) };
    modalOptions = options;
    const shortcut = !entry.isDir && /\.lnk$/i.test(entry.path);
    dialog.classList.toggle("shortcut-look", shortcut);
    header.querySelector(".shortcut-logo")?.remove();
    if (shortcut) {
      header.insertBefore(q.fileIcon(entry, "shortcut-logo", true), legend);
      q.scheduleIcons();
    }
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
      window.FileSkiffPDF.overlay(true);
      window.FileSkiffOffice.overlay(true);
    }
    dialog.focus({ preventScroll: true });
    return load(window.FileSkiffSlides.pageFor(item), rapid);
  }

  function close() {
    if (!dialog.open) return true;
    if (!canNavigate()) return false;
    editor = null;
    trail.length = 0;
    clearTimeout(stepTimer);
    lastStepAt = -Infinity;
    clearTimeout(feedbackTimer);
    feedback.hidden = true;
    epoch++;
    clear(body);
    dialog.classList.remove("picture-wide");
    dialog.close();
    window.FileSkiffPDF.overlay(false);
    window.FileSkiffOffice.overlay(false);
    item = lastData = modalOptions = null;
    return true;
  }

  dialog.addEventListener("cancel", event => { event.preventDefault(); close(); });
  dialog.addEventListener("keydown", event => {
    if (event.defaultPrevented || event.isComposing) return;
    const writing = /^(TEXTAREA|INPUT|SELECT)$/.test(event.target.tagName);
    const media = /^(AUDIO|VIDEO)$/.test(event.target.tagName);
    const key = event.key, ctrl = event.ctrlKey || event.metaKey;
    if (context.get(body)?.office?.handle(event)) return;
    const picture = context.get(body)?.picture;
    if (picture?.pdf && picture.handle(event)) return;
    if (key === "Escape") {
      event.preventDefault();
      if (event.target.matches(".preview-find")) dialog.focus({ preventScroll: true });
      else if (dialog.classList.contains("picture-wide")) {
        dialog.classList.remove("picture-wide");
        body.querySelector('[data-picture="expand"]')?.setAttribute("aria-pressed","false");
      }
      else close();
      return;
    }
    if (ctrl) {
      const find = body.querySelector(".preview-find, .preview-folder-filter");
      if (key.toLowerCase() === "f" && find) {
        event.preventDefault();
        if (find.closest(".text-search")?.hidden) body.querySelector("[data-text=find]")?.click();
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
    if (key === "F3" && body.querySelector("[data-text=find]")) {
      event.preventDefault();
      const bar = body.querySelector(".text-search");
      if (bar.hidden) body.querySelector("[data-text=find]").click();
      else bar.querySelector(event.shiftKey ? ".icon-up" : ".icon-down")?.closest("button")?.click();
      return;
    }
    if ((key === "Backspace" || (event.altKey && key === "ArrowLeft")) && trail.length) {
      event.preventDefault();
      if (!event.repeat) goBack();
      return;
    }
    if (event.altKey) return;
    if (!picture?.pdf && picture?.handle(event)) return;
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

    }
  });

  window.QingyuPreview = { configure, supports, info, failure, render, request, release, clear, show, close, pausePlayback,
    pictureKey: (host,event) => context.get(host)?.picture?.handle(event),
    officeKey: (host,event) => context.get(host)?.office?.handle(event),
    afterLook: callback => { deferredInline = callback; },
    playbackEpoch: () => playbackEpoch, isOpen: () => dialog.open };
})();
