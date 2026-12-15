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

  function command(id, label, value) {
    const row = node('div', 'integration-command');
    const caption = node('label', '', label);
    const field = node('textarea');
    field.id = id;
    field.readOnly = true;
    field.rows = 1;
    field.spellcheck = false;
    field.value = value;
    field.title = value;
    caption.htmlFor = field.id;
    const feedback = node('span', 'integration-copy-result');
    feedback.setAttribute('role', 'status');
    const copy = copyButton('copy' + id[0].toUpperCase() + id.slice(1), label, value, feedback);
    row.append(caption, field, copy, feedback);
    return row;
  }

  function commandExamples(info) {
    const heading = node('div', 'integration-line');
    const title = node('strong', '', t('命令示例', 'Command examples'));
    const feedback = node('span', 'integration-copy-result');
    feedback.setAttribute('role', 'status');
    const copyPath = copyButton('copyProgramPath', t('复制程序路径', 'Copy program path'),
      info.programPath, feedback, true);
    heading.append(title, feedback, copyPath);
    const note = node('p', 'integration-note', info.shortCommands
      ? t('可将示例路径替换为自己的文件或文件夹。', 'Replace the example paths with your own.')
      : t('请在程序所在目录打开命令提示符，再运行示例。', 'Run these examples in Command Prompt from the program folder.'));
    return [heading, note,
      command('openCommand', t('打开文件夹', 'Open folder'), info.openCommand),
      command('selectCommand', t('定位文件', 'Locate file'), info.selectCommand),
      command('queryCommand', t('查询当前窗口', 'Query this window'), info.queryCommand)];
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
    const directory = node('code', 'integration-exe');
    directory.id = 'pathDirectory';
    hint.textContent = t('重新打开终端后，即可在任意目录运行 fileskiff。', 'Reopen your terminal to run fileskiff from any folder.');
    section.append(line, hint, message, fixes, directory);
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
      directory.hidden = !enabled || !entry.directory;
      directory.textContent = entry.directory || '';
    }

    function lock(entry) {
      const blocked = !entry || Boolean(entry.conflict || entry.error);
      toggle.disabled = repair.disabled = remove.disabled = blocked;
    }

    return { section, message, update, lock };
  }

  function mount(host, tools) {
    const panel = node('section', 'integration-panel');
    panel.id = 'integrationPanel';
    const refresh = button('integrationRefresh', t('刷新状态', 'Refresh status'), () => request(), 'refresh');
    tools.append(refresh);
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
    body.append(menu, path.section, commands);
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
      commands.replaceChildren(...commandExamples(info));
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
    request();
  }

  window.FileSkiffIntegration = { mount };
})();
