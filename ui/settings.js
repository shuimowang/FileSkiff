(() => {
  'use strict';
  const q = window.Qingyu;
  const { t } = window.FileSkiffI18n;

  function node(tag, cls = '', text = '') {
    const el = document.createElement(tag);
    if (cls) el.className = cls;
    if (text) el.textContent = text;
    return el;
  }
  function icon(name) {
    const el = node('span', 'icon icon-' + name);
    el.setAttribute('aria-hidden', 'true');
    return el;
  }
  function button(id, title, click, cls = '') {
    const el = node('button', cls, title);
    el.type = 'button';
    el.id = id;
    el.addEventListener('click', click);
    return el;
  }

  function row(title, detail, input) {
    const root = node('label', 'pref-row');
    const copy = node('span', 'pref-copy');
    copy.append(node('span', 'pref-label', title));
    if (detail) copy.append(node('span', 'pref-note', detail));
    root.append(copy, input);
    return root;
  }
  function toggle(key, title, detail, after) {
    const checkbox = node('input', 'pref-switch');
    checkbox.id = 'pref-' + key;
    checkbox.type = 'checkbox';
    checkbox.setAttribute('role', 'switch');
    checkbox.setAttribute('aria-label', title);
    checkbox.checked = !!q.state.prefs[key];
    checkbox.addEventListener('change', () => {
      q.state.prefs[key] = checkbox.checked;
      q.save();
      after?.(checkbox.checked);
    });
    return row(title, detail, checkbox);
  }

  function themePicker() {
    const group = node('fieldset', 'pref-themes');
    group.append(node('legend', '', t('外观', 'Appearance')));
    for (const [value, label] of [
      ['system', t('跟随系统', 'System')],
      ['light', t('浅色', 'Light')],
      ['dark', t('深色', 'Dark')],
    ]) {
      const card = node('label', 'pref-theme pref-theme-' + value);
      const radio = node('input');
      radio.type = 'radio';
      radio.name = 'appearance';
      radio.value = value;
      radio.checked = q.state.prefs.theme === value;
      radio.addEventListener('change', () => { if (radio.checked) q.setTheme(value); });
      const sample = node('span', 'theme-sample');
      sample.setAttribute('aria-hidden', 'true');
      for (const scheme of value === 'system' ? ['light', 'dark'] : [value]) {
        const drawing = node('span', 'theme-drawing ' + scheme + '-sample');
        drawing.append(node('i'), node('i'), node('i'));
        sample.append(drawing);
      }
      const caption = node('span', 'theme-caption', label);
      caption.prepend(node('i'));
      card.append(radio, sample, caption);
      group.append(card);
    }
    return group;
  }

  function general(host, controls, context) {
    const language = node('select');
    language.id = 'language';
    language.setAttribute('aria-label', t('语言', 'Language'));
    window.FileSkiffI18n.fillLanguageMenu(language, q.state.prefs.language);
    language.addEventListener('change', async () => {
      language.disabled = true;
      try {
        await q.changeLanguage(language.value);
        if (language.isConnected) context.redraw();
      } catch (err) {
        language.value = q.state.prefs.language;
        language.disabled = false;
        context.error(err.message);
      }
    });
    const rows = node('div', 'pref-group');
    rows.append(
      row(t('语言', 'Language'), '', language),
      toggle('restoreTabs', t('启动时恢复标签页', 'Restore tabs on startup'),
        t('下次打开时继续浏览上次的目录。', 'Resume your folders next time you open FileSkiff.')),
      toggle('reduceMotion', t('减少界面动效', 'Reduce motion'),
        t('减少菜单、标签和窗口的过渡动画。', 'Reduce menu, tab and window transitions.'),
        value => document.documentElement.classList.toggle('reduce-motion', value))
    );
    if (!q.picker && q.activePane()?.path) {
      const trial = node('div', 'pref-row native-trial');
      const copy = node('div', 'pref-copy');
      const note = node('div', 'pref-note', t('在新窗口打开当前目录。无需 WebView2，默认启动方式不变。',
        'Open this folder in a new window without WebView2. Your default launch mode stays the same.'));
      note.id = 'nativeTrialHint';
      copy.append(node('div', 'pref-label', 'Rust + GPUI'), note);
      const launch = button('nativeTrial', t('试用原生窗口', 'Try native window'), async () => {
        if (launch.disabled) return;
        launch.disabled = true;
        context.error('');
        try {
          await q.rpc('native_trial', {path:q.activePane().path});
          if (launch.isConnected) context.close();
        } catch (err) {
          if (launch.isConnected) context.error(err.message);
          else q.toast(err.message, true);
        } finally {
          launch.disabled = false;
        }
      });
      launch.setAttribute('aria-describedby', note.id);
      launch.append(icon('native-trial'));
      trial.append(copy, launch);
      rows.append(trial);
    }
    controls.append(button('guideAgain', t('新手向导', 'Quick setup'), () => {
      context.close();
      window.FileSkiffWelcome.show();
    }));
    host.append(themePicker(), rows);
    window.FileSkiffBackground.mountGeneral(host);
  }

  function fileOptions(host) {
    const files = node('div', 'pref-group');
    const protectedRow = toggle('showProtected', t('显示受保护的系统文件', 'Show protected system files'),
      t('需同时开启「显示隐藏文件」。', 'Requires “Show hidden files”.'), () => q.refresh(true));
    const protect = enabled => {
      protectedRow.classList.toggle('unavailable', !enabled);
      protectedRow.querySelector('input').disabled = !enabled;
    };
    protect(q.state.prefs.showHidden);
    files.append(
      toggle('showExtensions', t('显示文件扩展名', 'Show file extensions'),
        t('在名称中保留 .pdf、.zip 等后缀。', 'Keep extensions such as .pdf and .zip visible.'), () => q.repaint()),
      toggle('showHidden', t('显示隐藏文件', 'Show hidden files'), '', enabled => {
        protect(enabled);
        q.refresh(true);
      }),
      protectedRow
    );
    const previews = node('div', 'pref-group');
    previews.append(
      toggle('showTips', t('悬停时显示信息', 'Show details on hover'),
        t('将鼠标停在文件或文件夹上查看详情。', 'Pause over a file or folder to see its details.')),
      toggle('autoPlay', t('预览时自动播放音视频', 'Autoplay audio and video'),
        t('关闭后，点击播放按钮才开始播放。', 'When off, use the play button to start playback.'),
        enabled => { if (!enabled) window.QingyuPreview.pausePlayback(); })
    );
    host.append(node('h3', 'pref-section', t('文件显示', 'File display')), files,
      node('h3', 'pref-section', t('预览', 'Preview')), previews);
  }

  function phone(host, tools, context) {
    const content = node('div', 'pref-phone-content');
    const footer = node('div', 'pref-edits');
    const status = node('span', 'pref-note');
    status.setAttribute('role', 'status');
    let pending = null, saving = false;
    const discard = button('lanCancelSettings', t('还原', 'Reset'), () => pending ? pending() : context.reset());
    const save = button('lanSaveSettings', t('保存', 'Save'), () => commit(), 'primary');
    const stay = button('phoneStay', t('继续编辑', 'Keep editing'), () => {
      pending = null;
      update();
    });
    footer.append(status, stay, discard, save);
    host.append(content, footer);
    const editor = window.FileSkiffLan.mountPhone(content, () => update());

    function update(saved = false) {
      const dirty = editor.dirty();
      if (!dirty) pending = null;
      footer.hidden = !dirty && !saved;
      save.hidden = discard.hidden = !dirty;
      stay.hidden = !pending;
      status.textContent = saved ? t('设置已保存', 'Saved')
        : pending ? t('保存更改？', 'Save changes?') : t('有未保存的更改', 'Unsaved changes');
      discard.textContent = pending ? t('放弃', 'Discard') : t('还原', 'Reset');
      context.dirty(dirty);
    }
    async function commit() {
      if (saving) return;
      const next = pending;
      saving = true;
      footer.inert = true;
      content.inert = true;
      let ok;
      try { ok = await editor.save(); }
      finally {
        saving = false;
        footer.inert = false;
        content.inert = false;
      }
      if (!ok) {
        pending = null;
        update();
        content.querySelector('[aria-invalid=true]')?.focus();
        return;
      }
      if (next) next();
      else if (context.fromTransfer) context.close();
      else update(true);
    }
    update();
    return next => {
      if (saving) return;
      if (!editor.dirty()) return next();
      pending = next;
      update();
      stay.focus({ preventScroll: true });
    };
  }

  function runningApp(context) {
    const { executable, managed, version, icon: image } = q.state.about;
    const card = node('section', 'pref-group maintenance-card maint-running');
    const header = node('div', 'maint-title');
    const logo = node('img', 'maint-logo');
    logo.src = image;
    logo.alt = '';
    header.append(logo, node('strong', '', t('当前程序', 'Running app')),
      node('span', 'maint-version', version),
      node('span', 'maint-tag', managed ? t('Quicker 动作', 'Quicker action') : t('独立版', 'Standalone')));
    card.append(header);
    if (!executable) {
      card.append(node('p', 'pref-note', t('无法读取当前程序路径。', 'The executable path is unavailable.')));
      return card;
    }

    const path = node('div', 'maint-path', executable);
    path.id = 'currentExePath';
    path.dir = 'ltr';
    path.tabIndex = 0;
    path.setAttribute('role', 'textbox');
    path.setAttribute('aria-readonly', 'true');
    path.setAttribute('aria-label', t('当前程序路径', 'Executable path'));
    path.addEventListener('keydown', event => {
      if (event.ctrlKey && !event.altKey && event.key.toLowerCase() === 'a') {
        event.preventDefault();
        window.getSelection().selectAllChildren(path);
      }
    });
    const controls = node('div', 'maint-actions');
    const copyLabel = t('复制路径', 'Copy path');
    const caption = node('span', '', copyLabel);
    caption.setAttribute('aria-live', 'polite');
    let reset;
    const copy = button('copyExePath', '', async () => {
      clearTimeout(reset);
      context.error('');
      copy.disabled = true;
      try {
        await q.rpc('copy_text', {text: executable});
        caption.textContent = t('已复制', 'Copied');
        copy.classList.add('copied');
        reset = setTimeout(() => {
          caption.textContent = copyLabel;
          copy.classList.remove('copied');
        }, 1800);
      } catch (error) {
        caption.textContent = copyLabel;
        copy.classList.remove('copied');
        if (copy.isConnected) context.error(error.message);
      } finally { copy.disabled = false; }
    });
    copy.append(icon('copy'), caption);
    const locate = button('locateExe', t('打开所在位置', 'Open file location'), async () => {
      context.close();
      try { await q.locateSearchItem({path: executable, reveal: true}, true); }
      catch (error) { q.toast(error.message, true); }
    });
    locate.prepend(icon('folder'));
    controls.append(copy, locate);
    card.append(path, controls);
    return card;
  }

  function maintenance(host, tools, context) {
    const managed = q.state.about.managed;
    const current = node('section', 'pref-group maintenance-card');
    const title = node('div', 'maint-title');
    title.append(icon('archive'), node('strong', '', t('旧版安装包', 'Old versions')));
    const summary = node('p', 'pref-note', managed
      ? t('新版启动后，自动清理此动作中已验证且不再使用的旧版。', 'After startup, the app removes verified, unused older copies from this action.')
      : t('独立版更新后，下次启动时自动移除已验证的旧程序。', 'Portable updates remove the verified previous copy on the next launch.'));
    const feedback = node('p', 'maint-result');
    feedback.setAttribute('role','status');
    current.append(title, summary);
    const exit = node('section', 'pref-group maintenance-card');
    const heading = node('div', 'maint-title');
    heading.append(icon('recycle'), node('strong', '', t('卸载青屿', 'Uninstall FileSkiff')));
    const hint = node('p', 'pref-note', t('关闭此窗口后打开卸载向导。可保留个人设置，也可清除设置、最近访问记录、监控规则、复制恢复记录和密码。', 'This window will close. The wizard lets you keep preferences or erase them along with recent history, monitor rules, copy recovery records and passwords.'));
    const start = button('uninstallButton', t('打开卸载向导', 'Open uninstall wizard'), async () => {
      start.disabled = true;
      try { await q.rpc('uninstall'); }
      catch (error) { context.error(error.message); start.disabled = false; }
    }, 'maint-uninstall');
    exit.append(heading, hint);
    if (managed) exit.append(node('p','pref-note',t('会保留 Quicker 动作，再次运行动作将重新下载。','The Quicker action stays installed. Running it downloads the app again.')));
    exit.append(start);
    host.append(runningApp(context), current, exit);
    if (!managed) return;
    const rows = node('div','maint-list');
    const controls = node('div','maint-actions');
    const refresh = button('scanPackages', t('刷新','Refresh'), scan);
    const clean = button('cleanPackages', t('清理所选','Remove selected'), remove);
    refresh.title = refresh.textContent;
    refresh.setAttribute('aria-label', refresh.textContent);
    refresh.replaceChildren(icon('refresh'));
    title.append(refresh);
    controls.append(clean);
    controls.hidden = true;
    current.append(rows, feedback, controls);
    const chosen = () => [...rows.querySelectorAll('input:checked')];
    function count() {
      clean.disabled = !chosen().length;
      const bytes = chosen().reduce((n,el)=>n+Number(el.dataset.size),0);
      clean.textContent = t('清理所选', 'Remove selected') + (bytes ? ' · ' + q.formatSize(bytes) : '');
    }
    async function scan(note = '') {
      rows.replaceChildren();
      controls.hidden = true;
      refresh.disabled = clean.disabled = true;
      feedback.textContent = t('正在读取…','Loading…');
      try {
        const items = await q.rpc('packages_list');
        const labels = {busy:t('正在使用','In use'),referenced:t('仍有引用','Referenced'),
          unverified:t('未验证','Unverified'),protected:t('已保护','Protected')};
        for (const item of items) {
          const row = node('label','maint-package');
          const checkbox = node('input');
          checkbox.type='checkbox';
          checkbox.value=item.id;
          checkbox.dataset.size=item.bytes;
          checkbox.disabled=!item.eligible;
          checkbox.addEventListener('change',count);
          row.title=item.path;
          const hash = item.name.match(/-([0-9a-f]{8})\.exe$/i)?.[1];
          const display = 'FileSkiff ' + item.version + (hash ? '  ·  ' + hash : '');
          checkbox.setAttribute('aria-label',item.name);
          row.append(checkbox,node('span','',display),node('small','',item.eligible?q.formatSize(item.bytes):labels[item.reason]||labels.protected));
          rows.append(row);
        }
        controls.hidden = !items.some(item => item.eligible);
        feedback.textContent = typeof note === 'string' && note ? note : items.some(item => item.reason === 'busy')
          ? t('请先关闭仍在使用旧版的窗口，再刷新列表。', 'Close windows using the old version, then refresh the list.')
          : items.length
          ? t('仅可清理已验证且无引用的旧版。','Only verified, unreferenced copies can be removed.')
          : t('没有旧版安装包。','No older copies found.');
        count();
      } catch(error) {feedback.textContent=error.message;}
      finally {refresh.disabled=false;}
    }
    async function remove() {
      const ids=chosen().map(item=>item.value);
      if(!ids.length)return;
      clean.disabled=refresh.disabled=start.disabled=true;
      for(const el of rows.querySelectorAll('input'))el.disabled=true;
      try {
        const result=await q.rpc('packages_remove',{ids});
        await scan(t('已清理','Removed')+' '+q.formatSize(result.bytes)+(result.skipped?' · '+t('保留','Keep')+' '+result.skipped:''));
      } catch(error){await scan(error.message);}
      finally {start.disabled=false;}
    }
    scan();
  }

  const pages = () => [
    ['general', 'generalButton', 'settings', t('常规', 'General'), general],
    ['desktop', 'desktopButton', 'desktop', t('青屿桌面', 'FileSkiff desktop'), window.FileSkiffDesktop.mount],
    ['files', 'filesButton', 'preview', t('文件与预览', 'Files & preview'), fileOptions],
    ['phone', 'phoneSettingsButton', 'lan-phone', t('手机互传', 'Phone transfers'), phone],
    ['integration', 'integrationButton', 'monitor', t('系统集成', 'System integration'), window.FileSkiffIntegration.mount],
    ['shortcuts', 'shortcutsButton', 'keyboard', t('键盘快捷键','Keyboard shortcuts'), window.FileSkiffShortcuts.mount],
    ['maintenance', 'maintenanceButton', 'history', t('清理与卸载', 'Cleanup & uninstall'), maintenance],
    ['about', 'aboutButton', 'info', t('关于', 'About'), window.FileSkiffAbout.mount],
  ];

  function show(initial = 'general') {
    if (document.getElementById('settingsDialog')) return;
    const dialog = node('dialog', 'dialog preferences');
    dialog.id = 'settingsDialog';
    dialog.setAttribute('aria-labelledby', 'settingsTitle');
    const rail = node('div', 'pref-rail');
    const nav = node('div', 'pref-nav');
    nav.setAttribute('role', 'tablist');
    nav.setAttribute('aria-orientation', 'vertical');
    const label = node('h2');
    label.id = 'settingsTitle';
    rail.append(label, nav);
    const main = node('div', 'pref-main');
    const header = node('header', 'pref-header');
    const title = node('h2');
    const tools = node('div', 'pref-tools');
    const close = button('settingsClose', '', () => request(() => dialog.close()), 'icon-button');
    close.append(icon('close'));
    header.append(title, tools, close);
    const content = node('div', 'pref-page');
    content.id = 'prefPage';
    content.setAttribute('role', 'tabpanel');
    const feedback = node('div', 'pref-warning');
    feedback.setAttribute('role', 'alert');
    main.append(header, content, feedback);
    dialog.append(rail, main);

    let active, guard, help;
    function openCommands(topic, trigger) {
      if (help || !dialog.open) return;
      const scroll = content.scrollTop;
      function back() {
        if (!help) return;
        help.remove();
        help = null;
        dialog.classList.remove('command-help-open');
        dialog.setAttribute('aria-labelledby', label.id);
        rail.hidden = main.hidden = false;
        content.scrollTop = scroll;
        const target = trigger?.isConnected ? trigger : tools.querySelector('#commandHelpButton');
        (target || close).focus({ preventScroll: true });
      }
      rail.hidden = main.hidden = true;
      dialog.classList.add('command-help-open');
      dialog.setAttribute('aria-labelledby', 'commandHelpTitle');
      help = window.FileSkiffCommandHelp.mount(dialog, topic, back, () => dialog.close());
    }
    function request(next) { if (guard) guard(next); else next(); }
    function activate(key, focus = false) {
      const [, id,, name, mount] = pages().find(item => item[0] === key);
      active = key;
      guard = null;
      dialog.dataset.page = key;
      const tab = nav.querySelector('#' + id);
      for (const button of nav.children) {
        button.tabIndex = button === tab ? 0 : -1;
        button.setAttribute('aria-selected', String(button === tab));
        button.classList.remove('dirty');
      }
      content.setAttribute('aria-labelledby', id);
      title.textContent = name;
      content.replaceChildren();
      tools.replaceChildren();
      feedback.textContent = '';
      guard = mount(content, tools, {
        error: message => { feedback.textContent = message; },
        dirty: dirty => tab.classList.toggle('dirty', dirty),
        reset: () => activate(key, true),
        redraw: () => { build(); activate(key); content.querySelector('#language')?.focus(); },
        close: () => dialog.close(),
        openCommands,
        fromTransfer: initial === 'phone',
      });
      content.scrollTop = 0;
      if (focus) tab.focus({ preventScroll: true });
      if (dialog.open && !q.state.prefs.reduceMotion && !matchMedia('(prefers-reduced-motion: reduce)').matches)
        content.animate([{ opacity: .72, transform:'translateY(3px)' }, { opacity:1, transform:'none' }], {duration:130,easing:'ease-out'});
    }
    function select(key) {
      if (key !== active) request(() => activate(key, true));
    }
    function build() {
      label.textContent = t('设置', 'Settings');
      nav.setAttribute('aria-label', label.textContent);
      close.title = t('关闭设置', 'Close settings');
      close.setAttribute('aria-label', close.title);
      nav.replaceChildren();
      for (const [key, id, glyph, name] of pages()) {
        const item = button(id, '', () => select(key), 'pref-nav-item');
        const caption = node('span', 'pref-nav-caption', name);
        if (key === 'about' && q.state.about?.version) {
          const version = node('small', 'pref-nav-version', q.state.about.version);
          version.dir = 'ltr';
          caption.append(version);
        }
        item.append(icon(glyph), caption);
        item.setAttribute('role', 'tab');
        item.setAttribute('aria-controls', 'prefPage');
        item.dataset.section = key;
        nav.append(item);
      }
    }
    nav.addEventListener('keydown', event => {
      if (!['ArrowDown','ArrowUp','Home','End'].includes(event.key)) return;
      event.preventDefault();
      const keys = pages().map(p => p[0]);
      let i = keys.indexOf(active);
      if (event.key === 'Home') i = 0;
      else if (event.key === 'End') i = keys.length-1;
      else i = (i+(event.key === 'ArrowDown' ? 1 : keys.length-1))%keys.length;
      select(keys[i]);
    });
    dialog.addEventListener('cancel', event => {
      event.preventDefault();
      if (help) help.cancel();
      else request(() => dialog.close());
    });
    dialog.addEventListener('close', () => dialog.remove(), {once:true});
    document.body.append(dialog);
    build();
    activate(initial);
    dialog.showModal();
    nav.querySelector('[aria-selected=true]').focus({preventScroll:true});
  }
  window.FileSkiffSettings = { show, themePicker };
})();
