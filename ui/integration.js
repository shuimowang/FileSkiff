(() => {
  'use strict';

  const q = window.Qingyu;
  const { t } = window.FileSkiffI18n;

  function node(tag, cls, text) {
    const el = document.createElement(tag);
    if (cls) el.className = cls;
    if (text) el.textContent = text;
    return el;
  }

  function button(id, label, click, glyph = '') {
    const control = node('button', glyph ? 'icon-button' : '');
    control.type = 'button';
    control.id = id;
    if (glyph) {
      const icon = node('span', 'icon icon-' + glyph);
      icon.setAttribute('aria-hidden', 'true');
      control.append(icon);
      control.title = label;
      control.setAttribute('aria-label', label);
    } else {
      control.textContent = label;
    }
    control.addEventListener('click', click);
    return control;
  }

  function copyButton(id, label, value, feedback, withText = false) {
    const copied = t('已复制', 'Copied');
    const name = withText ? label : t('复制', 'Copy ') + label;
    let reset;
    const copy = button(id, name, async () => {
      clearTimeout(reset);
      copy.disabled = true;
      try {
        await q.rpc('copy_text', { text: value });
        feedback.classList.remove('error');
        feedback.textContent = copied;
        copy.title = copied;
        copy.classList.add('copied');
        reset = setTimeout(() => {
          feedback.textContent = '';
          copy.title = name;
          copy.classList.remove('copied');
        }, 1800);
      } catch (error) {
        feedback.classList.add('error');
        feedback.textContent = error.message;
        copy.title = name;
        copy.classList.remove('copied');
      } finally {
        copy.disabled = false;
      }
    }, 'copy');
    if (withText) copy.append(node('span', '', label));
    copy.disabled = !value;
    return copy;
  }

  function commandExamples(info, openCommands) {
    const heading = node('div', 'integration-line');
    const title = node('strong', '', t('命令示例', 'Command examples'));
    const feedback = node('span', 'integration-copy-result');
    feedback.setAttribute('role', 'status');
    const copyPath = copyButton('copyProgramPath', t('复制程序路径', 'Copy program path'),
      info.programPath, feedback, true);
    heading.append(title, feedback, copyPath);
    const hint = info.shortCommands
      ? t('点击命令查看用法，点击右侧图标复制。', 'Click a command for details or use its copy icon.')
      : t('点击命令可查看用法。在终端运行短命令前，请先绑定上方 PATH。', 'Click a command for details. Link PATH above to run short commands in a terminal.');
    function command(id, label, value, topic) {
      const row = node('div', 'integration-command');
      const caption = node('span', 'command-name', label);
      const field = node('code', '', value);
      field.id = id;
      const view = button(id + 'Details', '', e => openCommands(topic, e.currentTarget));
      view.className = 'integration-read';
      view.title = t('命令帮助', 'Command help') + ' · ' + label;
      view.append(caption, field);
      const result = node('span', 'integration-copy-result');
      result.setAttribute('role', 'status');
      const copy = copyButton('copy' + id[0].toUpperCase() + id.slice(1), label, value, result);
      row.append(view, copy, result);
      return row;
    }
    const more = node('details', 'integration-more');
    more.append(node('summary', '', t('更多命令', 'More commands')),
      command('pickFileCommand', t('选择文件', 'Select a file'), 'fileskiff --pick-file --filter "*.zip;*.7z" --json', 'pick-file'),
      command('pickFolderCommand', t('选择文件夹', 'Choose folder'), 'fileskiff --pick-folder --json', 'pick-folder'),
      command('saveFileCommand', t('另存为', 'Save as'), 'fileskiff --save-file --name "Report" --filter "*.pdf" --json', 'save-file'),
      command('queryCommand', t('查询活动窗口', 'Query active window'), info.queryCommand, 'query'),
      command('selectionCommand', t('获取选中项', 'Get selection'), 'fileskiff --selection --json', 'selection'),
      command('windowsCommand', t('列出窗口', 'List windows'), 'fileskiff --list-windows --json', 'list-windows'),
      command('helpCommand', t('命令帮助', 'Command help'), 'fileskiff --help', 'open'));
    return [heading, node('p', 'integration-note', hint),
      command('openCommand', t('打开当前目录', 'Open current folder'), info.openCommand, 'open'),
      command('selectCommand', t('定位文件', 'Locate file'), info.selectCommand, 'select'),
      command('previewCommand', t('快速预览', 'Quick Look'), info.previewCommand, 'preview'), more];
  }

  function switchButton(id, title, description, click) {
    const control = button(id, '', click);
    control.className = 'integration-switch';
    control.title = title;
    control.setAttribute('role', 'switch');
    control.setAttribute('aria-label', title);
    control.setAttribute('aria-describedby', description);
    control.setAttribute('aria-checked', 'false');
    return control;
  }

  function pathTools(request) {
    const section = node('section', 'integration-path');
    const line = node('div', 'integration-line');
    const title = t('将 fileskiff 加入用户 PATH', 'Add fileskiff to your PATH');
    const state = node('span', 'integration-state');
    const toggle = switchButton('pathToggle', title, 'pathHint pathStatus', () => request('path', toggle.getAttribute('aria-checked') !== 'true'));
    line.append(node('strong', '', title), state, toggle);
    const hint = node('p', 'integration-note');
    hint.id = 'pathHint';
    const message = node('p', 'integration-note');
    message.id = 'pathStatus';
    message.setAttribute('role', 'status');
    const repair = button('pathRepair', t('修复命令', 'Repair command'), () => request('path', true));
    repair.className = 'primary';
    const remove = button('pathRemove', t('移除', 'Remove'), () => request('path', false));
    const fixes = node('div', 'integration-fixes');
    fixes.append(repair, remove);
    hint.textContent = t('重新打开终端后，即可在任意目录运行 fileskiff。', 'Reopen your terminal to run fileskiff from any folder.');
    section.append(line, hint, message, fixes);
    section.hidden = true;

    function update(entry) {
      section.hidden = !entry;
      if (!entry) return;
      const { enabled, conflict, external, stale, shadowed, error, available } = entry;
      // An older launcher can still open folders for this very EXE.
      const elsewhere = stale && available && !enabled;
      repair.textContent = elsewhere ? t('绑定当前版本', 'Use this version') : t('修复命令', 'Repair command');
      const issues = [];
      if (error) {
        issues.push(error);
      } else if (conflict) {
        issues.push(t('命令目录中有其他文件，青屿无法修改或移除它。',
          'The command folder contains other files. FileSkiff cannot change or remove it.'));
      } else {
        if (external) issues.push(t('此目录已在 PATH 中。关闭时只移除青屿创建的命令，保留原有 PATH 项。',
          'This folder is already on your PATH. Turning this off removes only the FileSkiff command and keeps your existing PATH entry.'));
        if (elsewhere) issues.push(t('命令已指向另一份青屿。需要切换时再绑定当前版本。', 'The command points to another installation. Switch only if you want to use this one.'));
        else if (stale) issues.push(t('命令缺失或已过期，请修复以使用当前程序。',
          'The command is missing or outdated. Repair it to use the current EXE.'));
        if (shadowed) issues.push(t('PATH 中的其他同名程序可能优先运行。请检查 PATH 顺序，或使用完整的 EXE 路径。',
          'Another fileskiff command on your PATH may run first. Check your PATH order or use the full EXE path.'));
      }
      state.textContent = error ? t('读取失败', 'Unavailable') : conflict ? t('目录冲突', 'Conflict')
        : elsewhere ? t('已绑定', 'Linked') : stale ? t('待修复', 'Needs repair')
        : enabled ? t('已启用', 'On') : t('已关闭', 'Off');
      state.classList.toggle('active', enabled && !stale && !conflict && !error);
      toggle.setAttribute('aria-checked', String(Boolean(enabled && !error)));
      toggle.hidden = Boolean(stale && !conflict && !error);
      fixes.hidden = !toggle.hidden;
      message.textContent = issues.join(' ');
      message.classList.toggle('error', Boolean(error || conflict || shadowed));
    }

    function lock(entry) {
      const blocked = !entry || Boolean(entry.conflict || entry.error);
      toggle.disabled = repair.disabled = remove.disabled = blocked;
    }

    return { section, message, update, lock };
  }

  function dialogTools(save, retryStandby) {
    const section = node('section', 'integration-dialogs');
    const title = t('增强文件选择窗口', 'File dialog tools');
    const line = node('div', 'integration-line');
    const state = node('span', 'integration-state', t('正在读取状态…', 'Reading status…'));
    state.id = 'dialogAssistState';
    const toggle = switchButton('dialogAssistToggle', title, 'dialogAssistState dialogAssistHint dialogAssistStatus',
      () => save({ dialogs: toggle.getAttribute('aria-checked') !== 'true' }));
    toggle.disabled = true;
    line.append(node('strong', '', title), state, toggle);
    const hint = node('p', 'integration-note', t(
      '在支持的 Windows 打开和另存为窗口中查找文件或切换目录。仍由你在原窗口确认。',
      'Find files or switch folders in supported Windows Open and Save As dialogs. Confirm in the original dialog.'));
    hint.id = 'dialogAssistHint';
    const message = node('p', 'integration-note');
    message.id = 'dialogAssistStatus';
    message.setAttribute('role', 'status');
    const retry = button('dialogAssistRetry', t('重试', 'Retry'), retryStandby);
    const options = node('div', 'dialog-options');
    options.hidden = retry.hidden = true;
    section.append(line, hint, message, retry, options);

    function choice(id, title, field) {
      const row = node('div', 'integration-line');
      const control = switchButton(id, title, 'dialogAssistStatus', () => {
        const enabled = control.getAttribute('aria-checked') !== 'true';
        save({ [field]: enabled });
      });
      row.append(node('span', '', title), control);
      options.append(row);
      return control;
    }
    const toolbar = choice('dialogToolbarToggle', t('显示快捷工具栏', 'Show the quick access bar'), 'dialogToolbar');
    const keys = choice('dialogKeysToggle', t('在文件窗口中使用快捷键', 'Use shortcuts in file dialogs'), 'dialogKeys');
    const shortcuts = node('div', 'dialog-keys');
    shortcuts.append(node('kbd', '', 'Ctrl+G'), node('span', '', t('切换到青屿当前目录', 'Go to the active FileSkiff folder')),
      node('kbd', '', 'Ctrl+Shift+O'), node('span', '', t('用青屿选择文件', 'Choose with FileSkiff')));
    options.append(shortcuts);

    const exclusions = node('details', 'integration-more');
    const summary = node('summary');
    const list = node('div', 'dialog-excluded-apps');
    const label = t('排除的应用', 'Excluded apps');
    const editor = node('div', 'dialog-exclude-editor');
    const name = node('input');
    name.id = 'dialogExcludeName';
    name.type = 'text';
    name.placeholder = 'chrome.exe';
    name.autocomplete = 'off';
    name.spellcheck = false;
    name.maxLength = 255;
    name.setAttribute('aria-label', t('应用文件名', 'Executable name'));
    name.setAttribute('aria-describedby', message.id);
    const add = button('dialogExcludeAdd', t('添加', 'Add'), addName);
    editor.append(name, add);
    exclusions.append(summary, editor, list);
    options.append(exclusions);
    let names = [];
    function addName() {
      const value = name.value.trim();
      if (!value || add.disabled) return;
      save({ dialogExcluded: [...names, value], previousExcluded: names }).then(ok => {
        if (!ok || !section.isConnected) return;
        name.value = '';
        add.disabled = true;
        name.focus({preventScroll:true});
      });
    }
    name.addEventListener('input', () => { add.disabled = !name.value.trim(); });
    name.addEventListener('keydown', event => {
      if (event.key !== 'Enter' || event.isComposing) return;
      event.preventDefault();
      if (!event.repeat) addName();
    });
    function lock(pending) {
      toggle.disabled = retry.disabled = options.inert = pending;
      section.setAttribute('aria-busy', String(pending));
    }
    function render(live, error) {
      const active = !!live?.dialogsActive;
      const paused = !!live?.dialogs && !active;
      const enabled = active || paused;
      lock(!live);
      state.textContent = !live ? t('读取失败', 'Unavailable') : paused ? t('已暂停', 'Paused')
        : active ? t('已启用', 'On') : t('已关闭', 'Off');
      state.classList.toggle('active', active);
      toggle.setAttribute('aria-checked', String(enabled));
      message.textContent = error || (paused && live.warning) || '';
      message.classList.toggle('error', !!message.textContent);
      retry.hidden = !paused;
      options.hidden = !enabled;
      if (!live) return;
      toolbar.setAttribute('aria-checked', String(live.dialogToolbar));
      keys.setAttribute('aria-checked', String(live.dialogKeys));
      shortcuts.hidden = !live.dialogKeys;
      names = live.dialogExcluded || [];
      summary.textContent = label + (names.length ? ' · ' + names.length : '');
      add.disabled = !name.value.trim();
      list.replaceChildren(...names.map((app, index) => {
        const chip = node('span', 'dialog-excluded-app');
        const caption = node('bdi', '', app);
        caption.title = app;
        chip.append(caption, button('dialogExcludeRemove' + index, t('移除', 'Remove') + ' ' + app,
          () => save({ dialogExcluded: names.filter(value => value !== app), previousExcluded: names }), 'close'));
        return chip;
      }));
    }
    return {section, render, lock};
  }

  function desktopTools(save, refresh) {
    const section = node('section', 'integration-desktop');
    const line = node('div', 'integration-line');
    const title = t('青屿桌面', 'FileSkiff desktop');
    const state = node('span', 'integration-state', t('正在读取状态…', 'Reading status…'));
    state.id = 'desktopState';
    const toggle = switchButton('desktopToggle', title, 'desktopHint desktopStatus',
      () => save({ value: toggle.getAttribute('aria-checked') !== 'true' }));
    line.append(node('strong', '', title), state, toggle);
    const hint = node('p', 'integration-note', t(
      '直接显示桌面文件和快捷方式。双击空白处可隐藏或显示所有图标和桌面窗口，右键可新建窗口并映射其他文件夹。',
      'Show desktop files and shortcuts. Double-click a blank area to hide or show all icons and desktop windows. Right-click to create a window for another folder.'));
    hint.id = 'desktopHint';
    const message = node('p', 'integration-note');
    message.id = 'desktopStatus';
    message.setAttribute('role', 'status');
    const retry = button('desktopRetry', t('重试', 'Retry'), () => save({ value: true }));
    section.append(line, hint, message, retry);
    let poll;
    retry.hidden = true;
    function lock(blocked) {
      toggle.disabled = retry.disabled = blocked;
      section.setAttribute('aria-busy', String(blocked));
    }
    function render(info, error) {
      clearTimeout(poll);
      const phase = info?.desktopState;
      const on = !!info?.desktop;
      const busy = phase === 'starting' || phase === 'stopping';
      lock(!info);
      toggle.setAttribute('aria-checked', String(on));
      state.classList.toggle('active', !!info?.desktopActive);
      state.textContent = !info ? t('读取失败', 'Unavailable') : busy ? t('正在应用更改…', 'Applying changes…') :
        info.desktopActive ? t('已启用', 'On') : on ? t('已暂停', 'Paused') : t('已关闭', 'Off');
      retry.hidden = !(on && phase === 'paused');
      message.classList.toggle('error', !!error || !retry.hidden);
      message.textContent = error || (!retry.hidden ? t('桌面尚未就绪，请重试或关闭青屿桌面。',
        'Desktop is not ready. Retry or turn off FileSkiff desktop.') : '');
      if (busy) poll = setTimeout(() => { if (section.isConnected) refresh(); }, 350);
    }
    lock(true);
    return { section, lock, render };
  }

  // The switches share a single profile snapshot. A saved
  // preference may still be on after the user exits the background process.
  function standbyTools() {
    const section = node('section', 'integration-win-e');
    const line = node('div', 'integration-line');
    const title = t('使用 Win+E 打开青屿', 'Use Win+E to open FileSkiff');
    const state = node('span', 'integration-state', t('正在读取状态…', 'Reading status…'));
    state.id = 'winEState';
    const toggle = switchButton('winEToggle', title, 'winEState winEHint winEStatus',
      () => update('winE', toggle.getAttribute('aria-checked') !== 'true'));
    toggle.disabled = true;
    line.append(node('strong', '', title), state, toggle);
    const hint = node('p', 'integration-note');
    hint.id = 'winEHint';
    const message = node('p', 'integration-note');
    message.id = 'winEStatus';
    message.setAttribute('role', 'status');
    const retry = button('winERetry', '', () => update(live?.winE ? 'retry' : 'status'));
    retry.hidden = true;
    section.append(line, hint, message, retry);
    const dialogs = dialogTools(patch => update('dialogs', undefined, patch), () => update('retry'));
    const desktop = desktopTools(patch => update('desktop', undefined, patch), () => update());

    let live, writing = false, serial = 0;
    function render(error) {
      // A slow shutdown may leave the old handler active for a moment.
      // Keep the switch on until another click can safely retry turning it off.
      const active = !!live?.winEActive;
      const enabled = active || !!live?.winE;
      const paused = enabled && !active;
      state.textContent = !live ? t('读取失败', 'Unavailable') : paused ? t('已暂停', 'Paused')
        : active ? t('已启用', 'On') : t('已关闭', 'Off');
      state.classList.toggle('active', active);
      toggle.setAttribute('aria-checked', String(enabled));
      toggle.disabled = !live;
      if (paused) {
        hint.textContent = t('Win+E 已暂停，恢复前仍打开 Windows 资源管理器。',
          'Win+E is paused. File Explorer handles it until you resume.');
      } else {
        hint.textContent = enabled
          ? t('关闭所有窗口后，按 Win+E 仍可唤出青屿。关闭此开关或从托盘退出青屿后，Win+E 恢复打开资源管理器。',
            'Win+E reopens FileSkiff even after all windows close. Turn this off or quit from the tray to restore File Explorer.')
          : t('开启后，按 Win+E 即可打开青屿或唤回最近使用的窗口。',
            'Use Win+E to open FileSkiff or bring back your most recent window.');
        if (live && !live.startup) {
          hint.textContent += ' ' + t('登录启动在「常规」中单独设置。',
            'Startup at sign-in is a separate setting in General.');
        }
      }
      message.textContent = error || (paused && live.warning) || '';
      message.classList.toggle('error', !!message.textContent);
      retry.hidden = !!live && !paused;
      retry.disabled = false;
      retry.textContent = paused ? t('恢复 Win+E', 'Resume Win+E') : t('重试', 'Retry');
    }

    async function update(action = 'status', value, patch) {
      if (writing) return;
      const ticket = ++serial;
      writing = action !== 'status';
      if (writing) {
        toggle.disabled = retry.disabled = true;
        dialogs.lock(true);
        desktop.lock(true);
        section.setAttribute('aria-busy', 'true');
        message.classList.remove('error');
        message.textContent = patch ? '' : t('正在应用更改…', 'Applying changes…');
      }
      let next, failure;
      try {
        next = await q.rpc('background', { action, value, ...patch });
      } catch (error) {
        failure = error.message;
        if (writing) {
          try { next = await q.rpc('background', { action: 'status' }); }
          catch (readError) { failure = readError.message; }
        }
      }
      if (ticket !== serial || !section.isConnected) return;
      writing = false;
      section.setAttribute('aria-busy', 'false');
      live = next;
      render(patch ? '' : failure);
      dialogs.render(live, action==='dialogs' ? failure : '');
      desktop.render(live, action==='desktop' ? failure : '');
      return !failure;
    }
    const refresh = () => update();
    section.addEventListener('refresh-standby', refresh);
    return { section, dialogs: dialogs.section, desktop:desktop.section, refresh };
  }

  // Re-check after a tray exit or another window changing the preference.
  window.addEventListener('focus', () => {
    document.querySelector('.integration-win-e')?.dispatchEvent(new Event('refresh-standby'));
  });

  function mount(host, tools, context) {
    const panel = node('section', 'integration-panel');
    panel.id = 'integrationPanel';
    const standby = standbyTools();
    const refresh = button('integrationRefresh', t('刷新状态', 'Refresh status'), () => {
      standby.refresh();
      request();
    }, 'refresh');
    const help = button('commandHelpButton', t('命令帮助', 'Command help'),
      e => context.openCommands('open', e.currentTarget), 'command-guide');
    help.append(node('span', '', t('命令帮助', 'Command help')));
    tools.append(help, refresh);
    const body = node('div', 'integration-body');
    const menu = node('section', 'integration-menu');
    const line = node('div', 'integration-line');
    const menuName = t('用青屿打开此目录', 'Open in FileSkiff');
    const toggle = switchButton('integrationToggle', menuName, 'integrationStatus', () => request('set', !status.enabled));
    const state = node('span', 'integration-state');
    line.append(node('strong', '', t('Windows 右键菜单', 'Windows context menu')), state, toggle);
    const description = node('p', 'integration-note', t(
      '在文件夹、文件夹空白处和磁盘的右键菜单中显示「用青屿打开此目录」。',
      'Show “Open in FileSkiff” when you right-click a folder, empty space in a folder, or a drive.'));
    const message = node('p', 'integration-note');
    message.id = 'integrationStatus';
    message.setAttribute('role', 'status');
    const repair = button('integrationRepair', '', () => request('set', true));
    repair.className = 'primary';
    const remove = button('integrationRemove', t('移除菜单', 'Remove entry'), () => request('set', false));
    const fixes = node('div', 'integration-fixes');
    fixes.append(repair, remove);
    menu.append(line, description, message, fixes);
    const path = pathTools(request);
    const commands = node('section', 'integration-commands');
    commands.id = 'commandExamples';
    commands.hidden = true;
    body.append(menu, standby.section, standby.desktop, standby.dialogs, path.section, commands);
    panel.append(body);
    host.append(panel);

    let status;
    function render(info) {
      const { enabled, partial, stale, conflict, menuError } = info;
      const needsRepair = partial || stale;
      const active = enabled && !conflict && !needsRepair && !menuError;
      state.textContent = menuError ? t('读取失败', 'Unavailable') : conflict ? t('名称冲突', 'Conflict')
        : needsRepair ? t('待更新', 'Needs attention')
        : active ? t('已启用', 'On') : t('已关闭', 'Off');
      state.classList.toggle('active', active);
      toggle.setAttribute('aria-checked', String(Boolean(active)));
      message.classList.toggle('error', Boolean(menuError || conflict));
      if (menuError) {
        message.textContent = menuError;
      } else if (conflict) {
        message.textContent = t('同名菜单项含有其他程序的内容，青屿无法修改或移除它。',
          'This menu entry contains data from another app. FileSkiff cannot change or remove it.');
      } else if (partial) {
        message.textContent = t('部分位置缺少菜单项。修复后，三个位置都会使用当前程序。',
          'Some entries are missing. Repair the menu to use this EXE in all three locations.');
      } else if (stale) {
        message.textContent = t('菜单与当前程序不一致。更新菜单可同步程序路径和显示名称。',
          'Update the menu to match the current EXE path and display name.');
      } else {
        message.textContent = '';
      }
      toggle.hidden = Boolean(needsRepair && !conflict && !menuError);
      fixes.hidden = !toggle.hidden;
      repair.textContent = partial ? t('修复菜单', 'Repair menu') : t('更新菜单', 'Update menu');
      path.update(info.pathEntry);
      commands.replaceChildren(...commandExamples(info, context.openCommands));
      commands.hidden = false;
    }

    // Opening and refreshing this panel only read status. Only the switch and repair
    // controls pass an explicit enabled flag to the host.
    async function request(action = 'status', enabled) {
      if (refresh.disabled) return;
      const write = action !== 'status';
      const target = action === 'path' ? status?.pathEntry : status;
      if (write && (!target || target.conflict || (action === 'path' ? target.error : target.menuError))) return;
      refresh.disabled = toggle.disabled = repair.disabled = remove.disabled = true;
      path.lock(null);
      const result = action === 'path' ? path.message : message;
      menu.setAttribute('aria-busy', 'true');
      result.classList.remove('error');
      result.textContent = write ? t('正在应用更改…', 'Applying changes…') : t('正在读取状态…', 'Reading status…');
      if (!status) fixes.hidden = commands.hidden = true;
      try {
        const next = await q.rpc('integration', write ? { action, enabled } : { action });
        if (!panel.isConnected) return;
        status = next;
        render(status);
      } catch (error) {
        // A failed change can invalidate the example paths, too.
        commands.hidden = true;
        if (action === 'path') {
          status.pathEntry = null;
        } else {
          status = null;
          fixes.hidden = true;
          state.textContent = '';
        }
        result.classList.add('error');
        result.textContent = error.message + t(' 请刷新状态后重试。', ' Refresh the status and try again.');
      } finally {
        menu.setAttribute('aria-busy', 'false');
        refresh.disabled = false;
        toggle.disabled = repair.disabled = remove.disabled = !status || Boolean(status.conflict || status.menuError);
        path.lock(status?.pathEntry);
      }
    }
    standby.refresh();
    request();
  }

  window.FileSkiffIntegration = { mount };
})();
