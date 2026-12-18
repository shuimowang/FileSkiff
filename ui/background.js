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
  function icon(name) {
    const el = node('span', 'icon icon-' + name);
    el.setAttribute('aria-hidden', 'true');
    return el;
  }

  function mountGeneral(host) {
    const group = node('div','pref-group bg-options');
    const feedback = node('div','bg-message');
    feedback.setAttribute('role','status');
    let live = null, pending = false;
    function row(title, hint, glyph, control) {
      const line = node(control ? 'label' : 'div','pref-row');
      const copy = node('span','pref-copy');
      const help = node('span','pref-note',hint);
      copy.append(node('span','pref-label',title),help);
      line.append(icon(glyph),copy);
      if (control) line.append(control);
      group.append(line);
      return help;
    }
    const startup = node('input','pref-switch');
    startup.id = 'pref-startup';
    startup.type = 'checkbox';
    startup.setAttribute('role','switch');
    const title = t('登录 Windows 时启动','Start when I sign in to Windows');
    const hint = t('登录后静默启动，自动恢复已启用的文件夹监控。','Start in the background and resume enabled folder monitors.');
    startup.setAttribute('aria-label',title);
    const help = row(title, hint, 'bg-login', startup);
    help.id = 'pref-startup-hint';
    startup.setAttribute('aria-describedby',help.id);
    startup.addEventListener('change', () => update('startup', startup.checked));
    row(t('关闭所有窗口后仍在系统托盘运行','FileSkiff stays in the system tray when all windows close'),
      t('单击托盘图标可重新打开。右键选择「退出青屿」可停止监控并完全退出。','Click the tray icon to reopen FileSkiff. Right-click it and choose Exit FileSkiff to stop monitoring and quit.'),
      'bg-tray');
    group.append(feedback);
    host.append(group);

    function note(text = '', error = false) {
      feedback.classList.toggle('error',error);
      feedback.textContent = text;
    }
    function render() {
      startup.checked = !!live?.startup;
      startup.disabled = pending || !live || !!live.startupError || !!live.scoped;
      help.textContent = live?.startupError || (live?.scoped
        ? t('独立索引范围不更改登录启动项。','A separate index scope cannot change sign-in settings.')
        : hint);
    }
    async function update(action, value) {
      if (pending) return;
      pending=true;
      note();
      render();
      try {
        live = await q.rpc('background', {action,value});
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
    update('status');
  }

  window.FileSkiffBackground = { mountGeneral };
})();
