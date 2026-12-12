(() => {
  "use strict";

  const q = window.Qingyu;
  const { t, onChange } = window.FileSkiffI18n;
  // An update belongs to the app, even when Settings is closed and reopened.
  let phase = "idle", result, errorMessage, received = 0;
  onChange(() => {
    // A native error is already localized in the previous language.
    if (phase === "failed") phase = "idle";
  });

  function size(bytes) {
    return (bytes / 1048576).toFixed(2) + " MiB";
  }

  function element(tag, name, text) {
    const node = document.createElement(tag);
    if (name) node.className = name;
    if (text) node.textContent = text;
    return node;
  }

  function button(id, label, click, glyph) {
    const control = element("button");
    control.type = "button";
    control.id = id;
    if (glyph) {
      const icon = element("span", "icon icon-" + glyph);
      icon.setAttribute("aria-hidden", "true");
      control.append(icon);
    }
    if (label) control.append(label);
    control.addEventListener("click", click);
    return control;
  }

  function iconButton(id, title, click, glyph) {
    const control = button(id, "", click, glyph);
    control.className = "icon-button";
    control.title = title;
    control.setAttribute("aria-label", title);
    return control;
  }

  async function openPage(page) {
    try {
      await q.rpc("project_page", { page });
    } catch (error) {
      const warning = document.getElementById("aboutFeedback");
      if (warning) warning.textContent = error.message;
    }
  }

  async function check() {
    if (phase === "checking" || phase === "downloading" || phase === "installed") return;
    phase = "checking";
    result = null;
    renderUpdate();
    try {
      result = await q.rpc("update_check");
      phase = result.newer ? "available" : "current";
    } catch (error) {
      errorMessage = error.message;
      phase = "failed";
    }
    renderUpdate();
  }

  async function install() {
    if (phase !== "available" || !result?.bytes) return;
    phase = "downloading";
    received = 0;
    renderUpdate();
    try {
      await q.rpc("update_install", { version: result.latest });
      phase = "installed";
    } catch (error) {
      errorMessage = error.message;
      phase = "failed";
    }
    renderUpdate();
  }

  function progress(bytes, total) {
    if (phase !== "downloading" || result?.bytes !== total) return;
    received = bytes;
    const bar = document.getElementById("updateProgress");
    if (!bar) return;
    bar.value = bytes;
    const percent = Math.floor(100 * bytes / total);
    document.getElementById("updateStatus").textContent = bytes === total
      ? t("正在校验 SHA-256…", "Verifying SHA-256…")
      : t("正在下载 ", "Downloading ") + percent + "% · " + size(bytes) + " / " + size(total);
  }

  function renderUpdate() {
    const area = document.getElementById("aboutUpdates");
    if (!area) return;
    const { managed, preview } = q.state.about;
    const status = element("div", "about-status");
    status.id = "updateStatus";
    status.setAttribute("role", "status");
    const controls = element("div", "about-controls");
    const release = button("aboutReleases", t("发布页", "Releases"), () => openPage("releases"), "external");
    const primary = button("checkUpdates", t("检查更新", "Check for updates"), check, "refresh");
    primary.className = "primary";
    area.dataset.phase = phase;
    area.replaceChildren(status);
    controls.append(release);
    switch (phase) {
      case "checking":
        status.textContent = t("正在检查 GitHub 上的版本…", "Checking GitHub for updates…");
        primary.disabled = true;
        controls.append(primary);
        break;
      case "current":
        status.textContent = result.latest === q.state.about.version
          ? t("已是最新版本。", "You’re up to date.")
          : t("暂无可用更新。GitHub 最新版本为 ", "No newer version available. Latest on GitHub: ") + result.latest;
        controls.append(primary);
        break;
      case "available": {
        const title = t("发现新版本 ", "New version available: ") + result.latest;
        if (managed) {
          status.textContent = title + t("。当前由 Quicker 管理，请更新动作。", ". Update the action in Quicker.");
          controls.append(button("quickerUpdate", t("打开动作页", "Open action page"), () => openPage("quicker")));
        } else if (result.bytes) {
          status.textContent = title + " · " + size(result.bytes);
          area.append(element("div", "about-note", t(
            "下载后将校验 SHA-256 并替换当前 EXE，重新打开后生效。",
            "The download will be verified with SHA-256 and replace this EXE. Reopen to use the new version.")));
          const download = button("installUpdate", t("下载并更新", "Download and update"), install, "download");
          download.className = "primary";
          controls.append(download);
        } else {
          status.textContent = title + t("。请从发布页手动下载。", ". Download it from Releases.");
          controls.append(primary);
        }
        break;
      }
      case "downloading": {
        const bar = element("progress");
        bar.id = "updateProgress";
        bar.max = result.bytes;
        bar.setAttribute("aria-label", t("下载更新", "Download progress"));
        area.append(bar);
        progress(received, result.bytes);
        const cancel = button("cancelUpdate", t("取消下载", "Cancel download"), async () => {
          cancel.disabled = true;
          const original = cancel.textContent;
          cancel.textContent = t("正在取消…", "Cancelling…");
          try {
            await q.rpc("update_cancel");
          } catch (error) {
            cancel.disabled = false;
            cancel.textContent = original;
            status.textContent = error.message;
          }
        });
        controls.append(cancel);
        break;
      }
      case "installed":
        status.textContent = t("已更新至 ", "Updated to ") + result.latest +
          t("。请关闭并重新打开青屿。", ". Close and reopen FileSkiff.");
        break;
      case "failed":
        status.textContent = errorMessage;
        controls.append(primary);
        break;
      default:
        status.textContent = preview
          ? t("手动检查正式版和预发布版。", "Check for stable and preview releases.")
          : t("手动检查正式版。", "Check for stable releases.");
        controls.append(primary);
    }
    area.append(controls);
  }

  function show(dialog, settings) {
    const info = q.state.about;
    if (!info) return;
    const panel = element("section", "about-panel");
    const header = element("header", "about-header");
    const back = iconButton("aboutBack", t("返回设置", "Back to settings"), () => {
      settings();
      dialog.querySelector("#aboutButton").focus();
    }, "back");
    const close = iconButton("aboutClose", t("关闭", "Close"), () => dialog.close(), "close");
    header.append(back, element("h2", "", t("关于", "About")), close);
    const identity = element("div", "about-identity");
    const logo = element("img");
    logo.src = info.icon;
    logo.alt = "";
    const name = element("div");
    const version = element("div", "about-version", t("当前版本 ", "Current version ") + info.version);
    version.id = "aboutVersion";
    name.append(element("strong", "", t("青屿 · FileSkiff", "FileSkiff")), version);
    identity.append(logo, name);
    const project = element("div", "about-project");
    project.append(element("div", "about-caption", t("GitHub 开源地址", "GitHub repository") + " · GPL-3.0-only"));
    const link = button("aboutRepository", info.repository, () => openPage("repository"));
    link.setAttribute("role", "link");
    link.title = info.repository;
    const linkRow = element("div", "about-link-row");
    const feedback = element("div", "about-feedback");
    feedback.id = "aboutFeedback";
    feedback.setAttribute("role", "status");
    const copy = iconButton("copyRepository", t("复制开源地址", "Copy repository URL"), async () => {
      try {
        await q.rpc("copy_text", { text: info.repository });
        feedback.textContent = t("开源地址已复制", "Repository URL copied");
        setTimeout(() => { feedback.textContent = ""; }, 2000);
      } catch (error) {
        feedback.textContent = error.message;
      }
    }, "copy");
    linkRow.append(link, copy);
    project.append(linkRow, feedback);
    const updates = element("section", "about-updates");
    updates.id = "aboutUpdates";
    panel.append(header, identity, project, updates);
    dialog.replaceChildren(panel);
    renderUpdate();
    back.focus({ preventScroll: true });
  }

  window.FileSkiffAbout = { show, progress };
})();
