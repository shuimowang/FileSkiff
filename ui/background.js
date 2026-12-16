(() => {
  'use strict';
  const q = window.Qingyu;
  const shortcuts = window.FileSkiffShortcuts;
  const { t } = window.FileSkiffI18n;

  function node(tag, cls, text) {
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

  // This row is shared by General and Keyboard shortcuts. The native host
  // acknowledges a setting only once Windows has accepted it.
  function mount(host, general) {
    const group = node('div','pref-group bg-options');
    const feedback = node('div','bg-message');
    feedback.setAttribute('role','status');
    const toggles = [];
    let live = null, recording = false, pending = false;
    function row(label, hint, glyph, control, kind = 'label') {
      const line = node(kind, 'pref-row');
      const copy = node('span', 'pref-copy');
      copy.append(node('span','pref-label',label),node('span','pref-note',hint));
      line.append(icon(glyph),copy,control);
      group.append(line);
      return line;
    }
    function toggle(key, title, hint, glyph) {
      const input = node('input','pref-switch');
      input.id = 'pref-' + key;
      input.type = 'checkbox';
      input.setAttribute('role','switch');
      input.setAttribute('aria-label',title);
      const line = row(title,hint,glyph,input);
      input.addEventListener('change', () => update(key, input.checked));
      toggles.push({key,input,line});
    }
    if (general) {
      toggle('startup', t('登录 Windows 时启动','Start when I sign in to Windows'),
        t('仅在后台待命，不打开文件窗口。','Start in the background without opening a window.'), 'bg-login');
      toggle('tray',t('在通知区域显示图标','Show an icon in the notification area'),
        t('点击图标打开青屿，右键可退出后台。','Click to open FileSkiff. Right-click to exit standby.'),'bg-tray');
    }
    const controls = node('div','bg-control');
    const capture = node('button','bg-key');
    capture.type = 'button';
    capture.id = 'summonHotkey';
    const clear = node('button','icon-button');
    clear.type='button';
    clear.id='summonClear';
    clear.title = t('清除唤出快捷键','Clear global shortcut');
    clear.setAttribute('aria-label',clear.title);
    clear.append(icon('close'));
    controls.append(capture, clear);
    const summon = t('全局快捷键唤出青屿','Show FileSkiff with a global shortcut');
    row(summon, t('从其他应用唤回最近的窗口。设置后，关闭窗口仍可唤出。',
      'Bring back the most recent window from any app, even after closing it.'), 'keyboard', controls, 'div');
    group.append(feedback);
    host.append(group);

    function note(text = '', error = false) {
      feedback.classList.toggle('error',error);
      feedback.textContent = text;
    }
    function render() {
      const key = live?.hotkey || '';
      for (const {key:id,input,line} of toggles) {
        input.checked = !!live?.[id];
        const locked = id === 'startup' && (live?.startupError || live?.scoped);
        input.disabled = pending || !live || !!locked;
        if (locked) line.querySelector('.pref-note').textContent = live.startupError ||
          t('独立索引范围不更改登录启动项。','A separate index scope cannot change sign-in settings.');
      }
      capture.disabled = clear.disabled = pending || !live;
      clear.hidden = !key;
      capture.classList.toggle('listening', recording);
      capture.textContent = recording ? t('请按组合键','Press a shortcut') :
        key || t('未设置','Not set');
      capture.setAttribute('aria-label', summon + ' · ' + capture.textContent);
      capture.title = recording ? capture.textContent : t('点击设置快捷键','Click to set a shortcut');
    }
    async function update(action, value) {
      if (pending) return;
      pending=true;
      recording=false;
      note();
      render();
      try {
        live = await q.rpc('background', {action,value});
        shortcuts.setGlobal(live.hotkey);
        if (live.warning) {
          note(live.warning,true);
          const retry = node('button','',t('重试','Retry'));
          retry.type='button';
          retry.addEventListener('click',()=>update('retry'));
          feedback.append(retry);
        }
      } catch (err) {
        note(err.message,true);
      } finally {pending=false;render();}
    }
    function stop() {
      if (!recording) return;
      recording=false;
      note();
      render();
    }
    capture.addEventListener('click', () => {
      if (recording) return stop();
      recording=true;
      capture.focus();
      note(t('按下组合键，例如 Ctrl+Alt+E。按 Esc 取消。','Press a shortcut such as Ctrl+Alt+E. Esc cancels.'));
      render();
    });
    capture.addEventListener('blur',stop);
    capture.addEventListener('keydown', event => {
      if (!recording || event.isComposing) return;
      event.preventDefault();
      event.stopPropagation();
      if (event.key === 'Escape' || event.key === 'Tab') return stop();
      if (event.repeat) return;
      if (['Control','Alt','Shift','Meta'].includes(event.key)) {
        capture.textContent = [event.ctrlKey && 'Ctrl', event.altKey && 'Alt', event.shiftKey && 'Shift',
          event.metaKey && 'Win', '…'].filter(Boolean).join('+');
        return;
      }
      const key=shortcuts.fromEvent(event);
      if (!key || !(event.ctrlKey || event.altKey || event.metaKey)) {
        note(t('请搭配 Ctrl、Alt 或 Windows 键。','Include Ctrl, Alt or the Windows key.'),true);
        return;
      }
      if (live?.hotkey === key) return stop();
      if (key === 'Win+E') {
        note(t('请在「系统集成」中单独设置 Win+E。', 'Set Win+E separately in System integration.'));
        return;
      }
      const conflict = shortcuts.conflict(key);
      if (conflict) {
        note(t('{key} 已分配给「{name}」，请先移除原绑定。','{key} is assigned to “{name}”. Clear it first.',{key,name:conflict}),true);
        return;
      }
      update('hotkey',key);
    });
    clear.addEventListener('click',()=>update('hotkey',''));
    update('status');
  }

  window.FileSkiffBackground = {
    mountGeneral(host) { mount(host,true); },
    mountHotkey(host) { mount(host,false); }
  };
})();
