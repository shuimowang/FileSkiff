(() => {
  'use strict';
  const q = window.Qingyu;
  const {t, fillLanguageMenu} = FileSkiffI18n;
  const make = (tag, cls, text) => {
    const n = document.createElement(tag);
    if (cls) n.className = cls;
    if (text) n.textContent = text;
    return n;
  };

  const desktop = window.FileSkiffDesktop;
  const checkDesktop = () => t('请在「设置 → 青屿桌面」中检查桌面状态。','Check the desktop status in Settings → FileSkiff desktop.');
  // An accepted request can still fail before the desktop surface attaches.
  // Let the user browse immediately, but report a failed start.
  async function verifyStart() {
    const until = performance.now() + 24000;
    while (performance.now() < until) {
      await new Promise(resolve => setTimeout(resolve,600));
      try {
        const live = await desktop.read();
        if (!live.desktop || live.desktopActive) return;
        if (!desktop.pending(live)) break;
      } catch { break; }
    }
    q.toast(checkDesktop(),true);
  }

  function show() {
    if (document.querySelector('dialog:modal')) return;
    const dialog = make('dialog','dialog welcome');
    dialog.id = 'welcomeGuide';
    dialog.setAttribute('aria-labelledby','guideTitle');
    const head = make('header');
    const logo = make('img');
    logo.alt = '';
    if (q.state.about?.icon) logo.src = q.state.about.icon;
    else logo.hidden = true;
    const title = make('h2');
    title.id = 'guideTitle';
    const lang = make('select');
    lang.id = 'guideLanguage';
    const close = make('button','icon-button');
    close.id = 'guideClose';
    close.append(make('span','icon icon-close'));
    head.append(logo,title,lang,close);
    const body = make('div','guide-body');
    const themes = make('div');
    const card = make('label','guide-desktop');
    const enable = make('input');
    enable.type = 'checkbox';
    enable.id = 'guideDesktop';
    enable.disabled = true;
    const copy = make('span','pref-copy');
    const heading = make('strong');
    heading.id = 'guideDesktopLabel';
    const detail = make('span','pref-note');
    detail.id = 'guideDesktopHint';
    enable.setAttribute('aria-labelledby',heading.id);
    enable.setAttribute('aria-describedby',detail.id);
    copy.append(heading,detail);
    card.append(enable,copy,desktop.illustration());
    const path = make('div','guide-path');
    const check = make('input');
    check.type = 'checkbox';
    check.id = 'guidePath';
    check.disabled = true;
    const label = make('label');
    label.htmlFor = check.id;
    label.id = 'guidePathLabel';
    const hint = make('span');
    hint.id = 'guidePathHint';
    check.setAttribute('aria-labelledby',label.id);
    check.setAttribute('aria-describedby',hint.id);
    const example = make('code', '', 'fileskiff --open .');
    path.append(check,label,hint,example);
    const tips = make('div','guide-tips');
    const error = make('div','guide-error');
    error.setAttribute('role','alert');
    const footer = make('footer');
    const skip = make('button');
    skip.id = 'guideSkip';
    const start = make('button','primary');
    start.id = 'guideStart';
    footer.append(skip,start);
    body.append(themes,card,path,tips,error);
    dialog.append(head,body,footer);

    let entry = null, busy = false;
    let current, touched = false;
    enable.onchange = () => { touched = true; };
    function paintDesktop() {
      heading.textContent = desktop.title();
      enable.disabled = busy || !current || desktop.pending(current);
      if (!touched) enable.checked = !!current?.desktop;
      card.setAttribute('aria-busy',String(current === undefined || desktop.pending(current)));
      detail.textContent = current === null || current?.desktopState === 'paused'
        ? checkDesktop()
        : desktop.description() + ' ' + t('可在「设置 → 青屿桌面」中关闭。','Turn it off in Settings → FileSkiff desktop.');
    }
    async function readDesktop() {
      try { current = await desktop.read(); } catch { current = null; }
      if (!dialog.open) return;
      paintDesktop();
      if (desktop.pending(current)) setTimeout(() => { if (dialog.open) readDesktop(); },350);
    }
    // Existing installations, competing aliases and incomplete registrations
    // are managed explicitly in Settings. This guide only offers a fresh opt-in.
    const eligible = e => e?.enabled === false && !e.error && !e.stale &&
      !e.conflict && !e.external && !e.shadowed && !e.available;
    function paintPath() {
      check.disabled = busy || !eligible(entry);
      if (!eligible(entry)) check.checked = Boolean(entry?.enabled);
      example.hidden = !eligible(entry);
      hint.textContent = !entry ? t('正在读取状态…','Reading status…')
        : eligible(entry) ? t(
          '重开终端后，用下方命令打开当前目录。可在「系统集成」中关闭。',
          'Reopen your terminal and run this command to open the current folder. You can turn it off in System integration.')
        : entry.enabled && !entry.stale && !entry.error && !entry.shadowed && !entry.conflict
          ? t('已启用。可在「设置 → 系统集成」中管理。','Already enabled. Manage it in Settings → System integration.')
          : t('请在「设置 → 系统集成」中检查命令状态。','Check the command in Settings → System integration.');
    }

    function render() {
      title.textContent = t('欢迎使用青屿','Welcome to FileSkiff');
      close.title = t('关闭','Close');
      close.setAttribute('aria-label',close.title);
      lang.setAttribute('aria-label',t('语言','Language'));
      fillLanguageMenu(lang, q.state.prefs.language);
      themes.replaceChildren(FileSkiffSettings.themePicker());
      label.textContent = t('将 fileskiff 加入用户 PATH','Add fileskiff to your PATH');
      tips.replaceChildren();
      for (const [key,name] of [
        ['Ctrl+F',t('全盘搜索','Search all drives')],
        [t('空格','Space'),t('预览文件','Preview files')],
        ['Ctrl+D',t('收藏当前目录','Save folder to favorites')]
      ]) {
        const item = make('span');
        item.append(make('kbd','',key),make('span','',name));
        tips.append(item);
      }
      skip.textContent = t('跳过','Skip');
      start.textContent = t('开始使用','Get started');
      paintDesktop();
      paintPath();
    }

    function lock(active) {
      busy = active;
      dialog.setAttribute('aria-busy',String(active));
      close.disabled = start.disabled = skip.disabled = lang.disabled = active;
      themes.inert = active;
      paintDesktop();
      paintPath();
    }
    async function status() {
      try {
        const info = await q.rpc('integration',{action:'status'});
        return info?.pathEntry || {error:true};
      } catch { return {error:true}; }
    }
    lang.addEventListener('change',async () => {
      if (busy) return;
      lock(true);
      try {
        await q.changeLanguage(lang.value);
        render();
      } catch (err) {
        lang.value = q.state.prefs.language;
        error.textContent = err.message;
      } finally {lock(false);lang.focus();}
    });

    async function finish(apply) {
      if (busy) return;
      const changeDesktop = apply && touched && current && enable.checked !== current.desktop;
      const wanted = enable.checked;
      let applyingDesktop = false;
      const addPath = apply && check.checked && eligible(entry);
      lock(true);
      error.textContent = '';
      try {
        if (addPath) {
          entry = await status();
          if (eligible(entry)) {
            const updated = await q.rpc('integration',{action:'path',enabled:true});
            entry = updated.pathEntry;
          }
          if (!entry?.enabled || entry.stale || entry.conflict || entry.shadowed || entry.error) {
            throw new Error(t('请在「设置 → 系统集成」中检查命令状态。','Check the command in Settings → System integration.'));
          }
        }
        if (changeDesktop) {
          // First launch can still be creating the profile needed by the background service.
          await q.saveNow({propagateError:true});
          applyingDesktop = true;
          const latest = await desktop.read();
          current = latest.desktop === wanted ? latest : await desktop.setEnabled(wanted);
          if (current.desktop !== wanted || current.desktopState === 'paused')
            throw new Error(desktop.pausedMessage());
          if (wanted && desktop.pending(current)) void verifyStart();
          touched = false;
        }
      } catch (err) {
        entry = await status();
        if (applyingDesktop) {
          touched = false;
          await readDesktop();
        }
        error.textContent = err.message;
        lock(false);
        error.scrollIntoView({block:'nearest'});
        return;
      }
      let saved = false;
      q.state.prefs.setupPending = false;
      try {
        await q.saveNow({propagateError:true});
        saved = true;
      } catch (err) {
        // Failing to save preferences should never lock the user in setup.
        q.toast(err.message,true);
      }
      dialog.close();
      dialog.remove();
      if (addPath && saved) q.toast(t('已启用 fileskiff 命令，请重新打开终端。','The fileskiff command is ready. Reopen your terminal.'));
      q.activePane()?.viewport?.focus({preventScroll:true});
    }
    close.addEventListener('click',()=>finish(false));
    skip.addEventListener('click',()=>finish(false));
    start.addEventListener('click',()=>finish(true));
    dialog.addEventListener('cancel',event=>{event.preventDefault();finish(false);});
    render();
    document.body.append(dialog);
    dialog.showModal();
    start.focus({preventScroll:true});
    readDesktop();
    status().then(value=>{if(dialog.open){entry=value;paintPath();}});
  }
  window.FileSkiffWelcome = {show};
})();
