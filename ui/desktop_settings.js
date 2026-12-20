(() => {
  'use strict';
  const {t} = window.FileSkiffI18n;
  const q = window.Qingyu;
  const node = (tag, cls, text) => {
    const el = document.createElement(tag);
    if (cls) el.className = cls;
    if (text) el.textContent = text;
    return el;
  };

  // A static illustration keeps first run independent of the user's files and wallpaper.
  function illustration() {
    const img = node('img', 'desk-scene');
    img.alt = '';
    img.draggable = false;
    img.src = 'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(`
      <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 122">
        <defs>
          <linearGradient id="sky" x2="0" y2="1">
            <stop stop-color="#74becf"/><stop offset=".68" stop-color="#feebc0"/>
          </linearGradient>
          <linearGradient id="sea" x2=".28" y2="1">
            <stop stop-color="#8ed9d4"/><stop offset="1" stop-color="#23889e"/>
          </linearGradient>
          <path id="folder" fill="#ffca57" d="M0 2Q0 0 2 0H7L9 2H17Q19 2 19 4V13Q19 15 17 15H2Q0 15 0 13Z"/>
          <g id="file"><path fill="#edf7ff" d="M0 0H9L14 5V17H0Z"/>
            <path fill="#8bbbe1" d="M9 0V5H14M3 8H11V10H3M3 12H9V14H3"/></g>
        </defs>
        <rect width="200" height="122" fill="url(#sky)"/>
        <circle cx="54" cy="51" r="17" fill="#fff7d6"/>
        <path fill="#619ba0" d="M0 55L14 46L36 61L54 65L95 45L152 70L200 52V84H0Z"/>
        <path fill="#25737c" d="M0 46L18 59L44 67L52 74L90 68L162 74L200 54V90H0Z"/>
        <path fill="url(#sea)" d="M0 74H200V122H0Z"/>
        <path fill="#fef9dd" opacity=".65" d="M41 77h29v1H41M53 80h12v1H53M35 84h23v1H35M45 88h23v1H45M29 92h22v1H29"/>
        <path fill="#135566" d="M200 78Q172 83 161 95T123 103L101 122H200Z"/>
        <path fill="#103948" d="M200 94L164 102L132 122H200Z"/>
        <g transform="translate(9 10) scale(.81)"><use href="#folder"/><use href="#file" x="2" y="32"/>
          <path stroke="#fff" stroke-width="2" d="M1 20h17M1 54h17"/></g>
        <g transform="translate(78 15)">
          <rect x="0" y="3" width="111" height="74" rx="7" fill="#123748" opacity=".23"/>
          <rect width="111" height="74" rx="7" fill="#143648" fill-opacity=".8" stroke="#ffffff75"/>
          <circle cx="10" cy="9" r="2" fill="#5ce2c8"/>
          <path stroke="#ffffffae" stroke-width="2" stroke-linecap="round" d="M17 9h26M90 9h5M92.5 6.5v5M102 9h1"/>
          <rect x="5" y="17" width="32" height="9" rx="3" fill="#a3fcef" opacity=".23"/>
          <path stroke="#75f4d1" stroke-width="2.6" stroke-linecap="round" d="M12 21.5h17"/>
          <path stroke="#ecfffc" stroke-width="2.6" stroke-linecap="round" d="M47 21.5h17M82 21.5h17"/>
          <use href="#folder" x="12" y="36"/><use href="#folder" x="46" y="36"/><use href="#file" x="83" y="35"/>
          <path stroke="#e2f6fd" stroke-width="2" stroke-linecap="round" d="M14 59h15M48 59h15M82 59h15"/>
        </g>
        <rect y="110" width="200" height="12" fill="#122d42" opacity=".72"/>
        <path stroke="#8ff1e5" stroke-width="6" d="M79 116h6M102 116h6"/>
        <path stroke="#fff0b2" stroke-width="6" d="M91 116h6M114 116h6"/>
      </svg>`);
    return img;
  }

  const title = () => t('启用青屿桌面', 'Enable FileSkiff desktop');
  const description = () => t('保留壁纸，在桌面上整理文件夹、拖放和预览文件。',
    'Keep your wallpaper and put folders on your desktop to drag, drop and preview files.');
  const read = () => q.rpc('background', {action:'status'});
  const setEnabled = value => q.rpc('background', {action:'desktop', value});
  const pending = status => ['starting','stopping'].includes(status?.desktopState);
  const pausedMessage = () => t('桌面尚未就绪，请重试或关闭青屿桌面。',
    'Desktop is not ready. Retry or turn off FileSkiff desktop.');

  function mount(host, tools) {
    const page = node('div','desktop-options');
    const refresh = node('button','icon-button');
    refresh.id = 'desktopRefresh';
    refresh.title = t('刷新状态','Refresh status');
    refresh.setAttribute('aria-label',refresh.title);
    refresh.append(node('span','icon icon-refresh'));
    tools.append(refresh);
    let live, layout, writing = false, timer, serial = 0;

    function switchControl(id, name, change) {
      const button = node('button','integration-switch');
      button.id = id;
      button.disabled = true;
      button.setAttribute('role','switch');
      button.setAttribute('aria-label', name);
      button.setAttribute('aria-checked','false');
      button.onclick = () => change(button.getAttribute('aria-checked') !== 'true');
      return button;
    }
    const hero = node('section','pref-group desk-hero');
    const line = node('div','desk-main-line');
    const state = node('span','integration-state',t('正在读取状态…','Reading status…'));
    state.id = 'desktopState';
    state.setAttribute('role','status');
    const toggle = switchControl('desktopToggle',title(), value => update({value}));
    toggle.setAttribute('aria-describedby','desktopState desktopHint desktopStatus');
    line.append(node('strong','',title()),state,toggle);
    const copy = node('div','desk-intro');
    const hint = node('div','pref-note',description());
    hint.id = 'desktopHint';
    copy.append(hint, node('div','pref-note',t('关闭后恢复 Windows 桌面，保留已设置的布局。',
      'Turn it off to restore the Windows desktop. Your layout is saved.')));
    const intro = node('div','desk-sample');
    intro.append(illustration(),copy);
    const status = node('div','desk-status');
    status.id = 'desktopStatus';
    status.setAttribute('role','alert');
    const retry = node('button','',t('重试','Retry'));
    retry.id = 'desktopRetry';
    retry.hidden = true;
    retry.onclick = () => update(live?.desktop ? {value:true} : null);
    hero.append(line,intro,status,retry);

    const options = node('section','pref-group');
    const nextStart = node('div','desk-deferred',t('以下设置在启用青屿桌面后生效。','The settings below take effect when you enable FileSkiff desktop.'));
    nextStart.hidden = true;
    options.append(nextStart);
    function row(name, detail, input) {
      const item = node('div','desk-row');
      const text = node('div','pref-copy');
      text.append(node('div','pref-label',name));
      if (detail) {
        const note = node('div','pref-note',detail);
        note.id = input.id + 'Hint';
        input.setAttribute('aria-describedby',note.id);
        text.append(note);
      }
      item.append(text,input);
      options.append(item);
    }
    const visibleName = t('显示桌面图标和组件','Show desktop icons and widgets');
    const visible = switchControl('desktopVisible',visibleName, show => update({hidden:!show}));
    row(visibleName,t('隐藏后可右键桌面，选择「显示桌面图标」恢复。','To bring them back, right-click the desktop and choose Show desktop icons.'),visible);
    const doubleName = t('双击空白处显示或隐藏','Double-click empty space to show or hide');
    const double = switchControl('desktopDoubleClick',doubleName, value => update({hideOnDoubleClick:value}));
    row(doubleName,'',double);
    const sizeName = t('桌面图标大小','Desktop icon size');
    const sizes = node('div','desk-sizes');
    sizes.setAttribute('role','group');
    sizes.setAttribute('aria-label',sizeName);
    for (const [key,name] of [['small',t('小图标','Small icons')],['medium',t('中图标','Medium icons')],['large',t('大图标','Large icons')]]) {
      const b = node('button','',name);
      b.dataset.desktopSize = key;
      b.setAttribute('aria-pressed','false');
      b.disabled = true;
      b.onclick = () => { if (layout?.desktopSize !== key) update({desktopSize:key}); };
      sizes.append(b);
    }
    row(sizeName,'',sizes);

    const tip = node('div','desk-tip');
    tip.append(node('span','icon icon-folder'),node('span','',t(
      '在桌面空白处右键选择「映射文件夹」，用标签页整理多个文件夹。选中文件后按空格预览。',
      'Right-click the desktop and choose Map folder to organize folders in tabs. Select a file and press Space to preview it.')));
    const mapped=node('button','command',t('打开原生映射窗口','Open native folder board'));
    mapped.type='button';
    mapped.title=t('用 GPUI 在独立窗口浏览已有映射，桌面布局保持不变。','Browse mapped folders in a separate GPUI window without changing the desktop layout.');
    mapped.addEventListener('click',async()=>{
      mapped.disabled=true;
      try{await q.rpc('native_trial',{mappings:true});}
      catch(e){q.toast(e.message||String(e),true);}
      finally{mapped.disabled=false;}
    });
    page.append(hero,options,tip,mapped);
    host.append(page);

    function render(error) {
      const on = !!live?.desktop;
      const busy = pending(live);
      const paused = on && !live.desktopActive && !busy;
      toggle.setAttribute('aria-checked', String(on));
      state.classList.toggle('active', !!live?.desktopActive);
      state.textContent = !live ? t('读取失败','Unavailable') : busy ? t('正在应用更改…','Applying changes…') :
        live.desktopActive ? t('已启用','On') : paused ? t('已暂停','Paused') : t('已关闭','Off');
      toggle.disabled = !live || busy;
      nextStart.hidden = !live || on;
      retry.hidden = !paused && !!live;
      status.textContent = error || (paused ? pausedMessage() : '');
      visible.setAttribute('aria-checked',String(!!layout && !layout.hidden));
      double.setAttribute('aria-checked',String(!!layout?.hideOnDoubleClick));
      for (const b of sizes.children)
        b.setAttribute('aria-pressed',String(layout?.desktopSize === b.dataset.desktopSize));
      for (const button of options.querySelectorAll('button')) button.disabled = !layout || !live || busy;
      refresh.disabled = retry.disabled = false;
      page.setAttribute('aria-busy',String(busy));
      if (busy) timer = setTimeout(() => { if (page.isConnected) update(); },350);
    }

    // The desktop and other windows can change the layout independently.
    // A stale write must reread the revision instead of overwriting new positions.
    async function update(change) {
      if (writing) return;
      clearTimeout(timer);
      const ticket = ++serial;
      writing = !!change;
      let failure = '';
      if (change) {
        page.setAttribute('aria-busy','true');
        for (const b of page.querySelectorAll('button')) b.disabled = true;
        refresh.disabled = true;
        try {
          if ('value' in change) await setEnabled(change.value);
          else await q.rpc('desktop_preferences',{action:'set',revision:layout.revision,...change});
        } catch (err) { failure = err.message; }
      }
      const [a,b] = await Promise.allSettled([read(),q.rpc('desktop_preferences',{action:'status'})]);
      if (ticket !== serial || !page.isConnected) return;
      writing = false;
      if (failure && layout && b.value && layout.revision !== b.value.revision && !('value' in change))
        failure = t('桌面布局已更新，请重新选择。','The desktop layout changed. Please choose again.');
      live = a.value;
      layout = b.value;
      render(failure || a.reason?.message || b.reason?.message);
    }
    refresh.onclick = () => update();
    page.addEventListener('refresh-desktop',() => update());
    update();
  }

  window.addEventListener('focus',() => {
    document.querySelector('.desktop-options')?.dispatchEvent(new Event('refresh-desktop'));
  });
  window.FileSkiffDesktop = {mount, illustration, title, description, read, setEnabled, pending, pausedMessage};
})();
