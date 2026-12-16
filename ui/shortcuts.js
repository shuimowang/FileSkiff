(() => {
  'use strict';

  const q = window.Qingyu;
  const { t, isChinese, onChange } = window.FileSkiffI18n;
  const modifiers = ['Ctrl', 'Alt', 'Shift', 'Win'];
  const arrows = {ArrowUp:'↑', ArrowDown:'↓', ArrowLeft:'←', ArrowRight:'→'};
  const punctuation = {
    Comma:',', Period:'.', Semicolon:';', Slash:'/', Backslash:'\\', Quote:"'",
    BracketLeft:'[', BracketRight:']', Backquote:'`', Minus:'-', Equal:'='
  };
  const keys = new Set(['Tab','Backspace','Delete','Insert','Space','Enter','Home','End',
    'PageUp','PageDown',...Object.keys(arrows), ...Object.values(punctuation)]);
  const keyName = name => keys.has(name) || /^(?:[0-9A-Z]|F(?:[1-9]|1[0-9]|2[0-4]))$/.test(name);

  // Use layout-aware Latin letters and physical keys for non-Latin input
  // layouts. Shifted punctuation keeps the base key on both save and lookup.
  function fromEvent(event) {
    if (event.isComposing || event.keyCode === 229 || event.getModifierState?.('AltGraph')) return '';
    let value = event.key;
    if (value === ' ' || event.code === 'Space') value = 'Space';
    else if (/^[a-z]$/i.test(value)) value = value.toUpperCase();
    else if (/^Key[A-Z]$/.test(event.code)) value = event.code.slice(3);
    else if (/^Digit[0-9]$/.test(event.code)) value = event.code.slice(5);
    else if (Object.hasOwn(punctuation,event.code)) value = punctuation[event.code];
    if (!keyName(value)) return '';
    return [event.ctrlKey && 'Ctrl',event.altKey && 'Alt',event.shiftKey && 'Shift',
      event.metaKey && 'Win',value].filter(Boolean).join('+');
  }

  function valid(chord) {
    if (typeof chord !== 'string' || chord.length > 36) return false;
    const parts = chord.split('+'), key = parts.pop();
    if (!keyName(key) || parts.includes('Win') ||
        modifiers.filter(name=>parts.includes(name)).join('+') !== parts.join('+')) return false;
    if (!parts.includes('Ctrl') && !parts.includes('Alt') && !/^F\d+$/.test(key)) {
      return !parts.length && ['Backspace','Delete','Enter','Space'].includes(key);
    }
    return !/^(Ctrl\+[1-9]|Alt\+(Tab|Shift\+Tab|F4|Space)|Ctrl\+Alt\+(Delete|Tab)|Ctrl\+Space|Ctrl\+Shift\+Space)$/.test(chord);
  }

  function catalog() {
    return [
      [t('窗口与标签页','Windows and tabs'),[
        ['settings', t('设置','Settings'), 'Ctrl+,'],
        ['shortcuts', t('键盘快捷键','Keyboard shortcuts'), 'Ctrl+Shift+P'],
        ['newWindow', t('新建窗口','New window'), 'Ctrl+N'],
        ['newTab', t('新建标签页','New tab'), 'Ctrl+T'],
        ['duplicateTab', t('复制标签页','Duplicate tab')],
        ['closeTab', t('关闭标签页','Close tab'), 'Ctrl+W','Ctrl+F4'],
        ['reopenTab', t('重新打开关闭的标签页','Reopen closed tab'), 'Ctrl+Shift+T'],
        ['nextTab', t('下一个标签页','Next tab'), 'Ctrl+Tab','Ctrl+PageDown'],
        ['previousTab', t('上一个标签页','Previous tab'), 'Ctrl+Shift+Tab','Ctrl+PageUp'],
      ]],
      [t('导航与视图','Navigation and view'),[
        ['address', t('编辑地址','Edit address'), 'Ctrl+L','Alt+D'],
        ['filter', t('筛选当前目录','Filter this folder'), 'Ctrl+K'],
        ['search', t('全盘搜索','Search'), 'Ctrl+F'],
        ['locate', t('打开所在位置','Open file location'), 'Ctrl+Enter'],
        ['locateNew', t('在新标签页中定位','Locate in new tab'), 'Ctrl+Shift+Enter'],
        ['back', t('后退','Back'), 'Alt+ArrowLeft','Backspace'],
        ['forward', t('前进','Forward'), 'Alt+ArrowRight'],
        ['up', t('上一级','Up'), 'Alt+ArrowUp'],
        ['history', t('浏览记录','Folder history'), 'Alt+ArrowDown'],
        ['refresh', t('刷新','Refresh'), 'F5'],
        ['pin', t('切换常用位置收藏','Toggle favorite'), 'Ctrl+D'],
        ['sidebar', t('切换侧栏','Toggle sidebar'), 'Ctrl+B'],
        ['split', t('双栏','Split')],
        ['otherPane', t('切换双栏焦点','Switch panes'), 'F6'],
        ['preview', t('切换预览栏','Toggle preview pane'), 'Alt+P'],
        ['quickLook', t('完整预览','Quick Look'), 'Space'],
      ]],
      [t('文件操作','File operations'),[
        ['open', t('打开','Open'), 'Enter'],
        ['newFolder', t('新建文件夹','New folder'), 'Ctrl+Shift+N'],
        ['rename', t('重命名','Rename'), 'F2'],
        ['selectAll', t('全选','Select all'), 'Ctrl+A'],
        ['copy', t('复制','Copy'), 'Ctrl+C'],
        ['cut', t('剪切','Cut'), 'Ctrl+X'],
        ['paste', t('粘贴','Paste'), 'Ctrl+V'],
        ['copyPath', t('复制路径','Copy path'), 'Ctrl+Shift+C'],
        ['copyAddress', t('复制当前文件夹路径','Copy this folder’s path')],
        ['recycle', t('移到回收站','Move to Recycle Bin'), 'Delete'],
        ['properties', t('属性','Properties'), 'Alt+Enter'],
        ['contextMenu', t('打开右键菜单','Open context menu'), 'Shift+F10'],
        ['undo', t('撤销','Undo'), 'Ctrl+Z'],
        ['redo', t('重做','Redo'), 'Ctrl+Y'],
      ]],
      [t('工具','Tools'),[
        ['terminal', t('在此打开终端','Open terminal here')],
        ['shelf', t('暂存清单','File shelf'), 'Ctrl+Shift+S'],
        ['shelfAdd', t('加入暂存清单','Add to file shelf'), 'Alt+S'],
        ['operations', t('操作记录','Operations')],
        ['archive', t('压缩与解压','Create or extract an archive')],
        ['lan', t('局域网互传','LAN transfer')],
        ['monitor', t('监控文件夹','Monitor folder')],
      ]]
    ];
  }

  const maxKeys = 3;
  let groups, commands, byChord, globalKey = '';
  const changed = new Set();
  function rebuild() {
    const stored = q.state.prefs.shortcuts;
    const bindings = Object.create(null);
    groups = catalog();
    commands = new Map();
    byChord = new Map();
    for (const [, rows] of groups) for (const [id, label, ...defaults] of rows) {
      const saved = stored?.[id];
      const custom = Array.isArray(saved) && saved.length <= maxKeys && saved.every(valid);
      const assigned = [...new Set(custom ? saved : defaults)].filter(key => !byChord.has(key));
      if (assigned.join('|') !== defaults.join('|')) bindings[id] = assigned;
      for (const key of assigned) byChord.set(key,id);
      commands.set(id,{id, label, defaults, assigned});
    }
    q.state.prefs.shortcuts = bindings;
    updateHints();
    for (const fn of changed) fn();
  }

  const display = key => key.split('+').map(k=>arrows[k] || k).join('+');
  const format = id => commands.get(id)?.assigned.map(display).join(' / ') || '';
  const first = id => display(commands.get(id)?.assigned[0] || '');
  function title(id, caption) {
    const key = format(id);
    return key ? caption + (isChinese() ? '（' + key + '）' : ' (' + key + ')') : caption;
  }
  function updateHints() {
    const selectors = {address:'#address', locate:'#searchLocate', open:'#searchOpen'};
    for (const {id,label,assigned} of commands.values()) {
      for (const target of document.querySelectorAll(selectors[id] || '[data-action="' + id + '"]')) {
        if (id === 'pin') {
          const pin = q.isPinned(q.activePane()?.path || '');
          target.title = title(id, pin ? t('从常用位置移除','Remove from favorites') : t('添加到常用位置','Add to favorites'));
        } else target.title = title(id, label);
        if (id === 'back' || id === 'forward')
          target.title += ' · ' + t('右键查看浏览记录','Right-click for folder history');
        const kbd = target.querySelector('kbd');
        if (kbd) {
          kbd.textContent = first(id);
          kbd.hidden = !kbd.textContent;
        }
        if (assigned.length)
          target.setAttribute('aria-keyshortcuts', assigned.map(key => key.replace('Ctrl+','Control+')).join(' '));
        else target.removeAttribute('aria-keyshortcuts');
      }
    }
  }
  function conflict(chord) {
    const id = byChord.get(chord);
    if (id) return commands.get(id).label;
    if (/^Ctrl\+[1-9]$/.test(chord)) return t('切换标签页','Switch tabs');
    return '';
  }

  function mount(host, tools, context) {
    const make = (tag, cls, text) => {
      const node = document.createElement(tag);
      if (cls) node.className = cls;
      if (text) node.textContent = text;
      return node;
    };
    function button(cls,label,glyph) {
      const node = make('button', cls);
      node.type = 'button';
      node.setAttribute('aria-label', label);
      node.title = label;
      if (glyph) {
        const symbol = make('span','icon icon-'+glyph);
        symbol.setAttribute('aria-hidden','true');
        node.append(symbol);
      }
      return node;
    }
    const root = make('section','shortcut-editor');
    root.id = 'shortcutEditor';
    const header = make('div','shortcut-header');
    const input = make('input');
    input.type = 'search';
    input.id = 'shortcutSearch';
    input.placeholder = t('搜索命令或按键','Search commands or keys');
    input.setAttribute('aria-label', input.placeholder);
    input.autocomplete = 'off';
    input.spellcheck = false;
    const icon = make('span','icon icon-search');
    icon.setAttribute('aria-hidden','true');
    const reset = button('shortcut-reset',t('恢复全部默认快捷键','Restore all default shortcuts'),'refresh');
    reset.id = 'shortcutReset';
    const restore = t('恢复默认','Restore defaults');
    reset.append(make('span','',restore));
    const message = make('div','shortcut-message');
    message.setAttribute('role','status');
    const globalHost = make('div','shortcut-global');
    const list = make('div','shortcut-list');
    header.append(icon,input,reset);
    root.append(header,message,globalHost,list);
    host.append(root);
    window.FileSkiffBackground?.mountHotkey(globalHost);

    let listening = null, updating = false, confirming = false;

    function note(text = '', isError = false) {
      message.textContent = text;
      message.classList.toggle('error', isError);
    }
    function stop() {
      listening?.cancel();
      if (confirming) {
        confirming = false;
        reset.classList.remove('confirm');
        reset.lastChild.textContent = restore;
      }
      note();
    }
    function taken(key, id, slot) {
      if (key === globalKey) return t('全局快捷键','Global shortcut');
      if (byChord.get(key) === id && commands.get(id).assigned[slot] === key) return '';
      return conflict(key);
    }
    async function save(id, keys) {
      if (updating) return;
      stop();
      // Clearing a key only disables this binding. Other windows may have
      // changed a different command since this window loaded its preferences.
      const before = q.state.prefs.shortcuts;
      q.state.prefs.shortcuts = id ? { ...before, [id]:keys } : {};
      updating = true;
      root.setAttribute('aria-busy','true');
      rebuild();
      render();
      try {
        await q.saveNow({propagateError:true});
        if (root.isConnected) note(t('设置已保存','Saved'));
      } catch(error) {
        q.state.prefs.shortcuts = before;
        rebuild();
        if (root.isConnected) {
          render();
          note(error.message || String(error), true);
        }
      } finally {
        updating = false;
        root.removeAttribute('aria-busy');
      }
    }

    function record(trigger, cmd, slot) {
      if (updating) return;
      stop();
      const caption = [...trigger.childNodes];
      const help = t('请按新的组合键，Esc 取消。','Press a new shortcut. Esc cancels.');
      const capture = event => {
        event.stopPropagation();
        event.preventDefault();
        if (event.repeat) return;
        if (event.key === 'Escape') { stop(); return; }
        const chord = fromEvent(event);
        if (!chord) {
          if (['Control','Alt','Shift','Meta'].includes(event.key)) {
            trigger.textContent = modifiers.filter((_,i) => [event.ctrlKey,event.altKey,event.shiftKey,event.metaKey][i]).join('+') + '+…';
            note(help);
          } else note(t('此按键不可用，请换一个组合。','This key is unavailable. Try a different shortcut.'),true);
          return;
        }
        trigger.textContent = display(chord);
        if (!valid(chord)) {
          note(t('请使用 Ctrl 或 Alt 组合键，或可用的功能键。','Use a Ctrl or Alt combination or an available function key.'),true);
          return;
        }
        const duplicate = taken(chord, cmd.id, slot);
        if (duplicate) {
          note(t('{key} 已分配给「{name}」，请先移除原绑定。','{key} is assigned to “{name}”. Clear it first.',{key:display(chord),name:duplicate}),true);
          return;
        }
        const keys = cmd.assigned.slice();
        if (keys[slot] === chord) return stop();
        keys[slot] = chord;
        save(cmd.id, keys);
      };
      const cancel = () => {
        trigger.removeEventListener('keydown', capture);
        trigger.removeEventListener('blur', stop);
        trigger.classList.remove('listening');
        trigger.replaceChildren(...caption);
        listening = null;
      };
      listening = { cancel };
      trigger.classList.add('listening');
      trigger.textContent = t('按下快捷键…','Press keys…');
      trigger.focus({preventScroll:true});
      trigger.addEventListener('keydown',capture);
      trigger.addEventListener('blur',stop);
      note(help);
      trigger.scrollIntoView({block:'nearest'});
    }

    function row(command) {
      const {id, label, assigned, defaults} = command;
      const row = make('div','shortcut-row');
      row.dataset.command = id;
      const name = make('span','shortcut-label',label);
      const keys = make('div','shortcut-bindings');
      const binding = (key,slot) => {
        const wrap = make('div','shortcut-binding');
        const trigger = button('shortcut-capture',label + ' · ' + (key || t('设置快捷键','Set shortcut')));
        trigger.textContent = key ? display(key) : t('未设置','Not set');
        trigger.addEventListener('click',()=>record(trigger,command,slot));
        wrap.append(trigger);
        if (key) {
          const remove = button('shortcut-icon remove',t('移除快捷键','Remove shortcut')+' · '+key,'close');
          remove.addEventListener('click',()=>save(id,assigned.filter((_,i)=>i!==slot)));
          wrap.append(remove);
        } else wrap.classList.add('empty');
        keys.append(wrap);
      };
      if (assigned.length) assigned.forEach(binding);
      else binding('',0);
      const options = make('div','shortcut-controls');
      if (assigned.length && assigned.length < maxKeys) {
        const add = button('shortcut-icon', t('添加快捷键','Add shortcut')+' · '+label,'add');
        add.addEventListener('click',()=>record(add, command, assigned.length));
        options.append(add);
      }
      if (Object.hasOwn(q.state.prefs.shortcuts,id)) {
        const undo = button('shortcut-icon',restore + ' · ' + label,'refresh');
        undo.addEventListener('click',()=>{
          const collision = defaults.find(key => key===globalKey || (byChord.has(key) && byChord.get(key)!==id));
          if (collision) {
            const name = collision===globalKey ? t('全局快捷键','Global shortcut') : conflict(collision);
            note(t('{key} 已分配给「{name}」，请先移除原绑定。','{key} is assigned to “{name}”. Clear it first.',{key:display(collision),name}),true);
          } else save(id,defaults);
        });
        options.append(undo);
      }
      row.append(name,keys,options);
      return row;
    }

    function render() {
      const normalize = s=>s.normalize('NFKC').toLowerCase().replaceAll('control','ctrl').replace(/[\s+]/g,'');
      const query = normalize(input.value);
      const out = document.createDocumentFragment();
      let count = 0;
      const exact = query && [globalKey, ...byChord.keys()].find(k => normalize(k) === query || normalize(display(k)) === query);
      globalHost.hidden = !!query && (exact ? globalKey !== exact :
        !normalize([globalHost.textContent,globalKey].join(' ')).includes(query));
      for (const [heading,items] of groups) {
        const group = make('div','shortcut-group');
        for (const [id] of items) {
          const cmd = commands.get(id);
          const terms = [id,cmd.label,heading,...cmd.assigned,...cmd.assigned.map(display)];
          if (!cmd.assigned.length) terms.push(t('未设置','Not set'));
          if (exact ? !cmd.assigned.includes(exact) : query && !terms.some(term=>normalize(term).includes(query))) continue;
          group.append(row(cmd));
          count++;
        }
        if (group.childElementCount) out.append(make('h3','shortcut-heading',heading),group);
      }
      if (!count && globalHost.hidden) out.append(make('p','shortcut-empty',t('没有匹配项','No matches')));
      list.replaceChildren(out);
      reset.disabled = !Object.keys(q.state.prefs.shortcuts).length;
    }
    input.addEventListener('input',()=>{ stop(); render(); });
    root.addEventListener('keydown',event=>{
      if (event.defaultPrevented || event.isComposing || event.target.closest('.shortcut-global')) return;
      if (event.key === 'Escape' && (confirming || input.value)) {
        event.preventDefault();
        stop();
        if(input.value) {input.value='';render();input.focus();}
      }
      if (event.ctrlKey && event.key.toLowerCase()==='f') {
        event.preventDefault();
        input.focus(); input.select();
      } else if (event.target === input && !event.metaKey && (event.ctrlKey || event.altKey || /^F\d+$/.test(event.key))) {
        // Keep editing, selection, range movement and native clipboard keys.
        if (event.ctrlKey && !event.altKey && (/^[acvxyz]$/i.test(event.key) ||
            ['Home','End','Backspace','Delete','ArrowLeft','ArrowRight'].includes(event.key))) return;
        const chord = fromEvent(event);
        if (!chord || !valid(chord)) return;
        event.preventDefault();
        input.value = display(chord);
        input.select();
        render();
      }
    });
    reset.addEventListener('click',()=>{
      if (updating) return;
      if (!confirming) {
        stop();
        if (globalKey && [...commands.values()].some(cmd=>cmd.defaults.includes(globalKey))) {
          note(t('{key} 已分配给「{name}」，请先移除原绑定。','{key} is assigned to “{name}”. Clear it first.',{key:display(globalKey),name:t('全局快捷键','Global shortcut')}),true);
          return;
        }
        confirming=true;
        note(t('再次点击以重置窗口内的快捷键。全局快捷键将保留。','Click again to reset in-app shortcuts. The global shortcut will be kept.'));
        reset.classList.add('confirm');
        reset.lastChild.textContent=t('确认重置','Confirm reset');
      } else save(null);
    });
    reset.addEventListener('blur',()=>{ if(confirming) stop(); });
    render();
  }

  // Keep the persistent representation sparse. A new command added in an
  // update automatically receives its default keys in an existing profile.
  function load(saved) {
    q.state.prefs.shortcuts = saved || {};
    rebuild();
  }
  onChange(rebuild);
  rebuild();
  window.FileSkiffShortcuts = {
    mount, load, fromEvent, conflict, title, first, format,
    setGlobal(value) { globalKey = value || ''; },
    action: event => byChord.get(fromEvent(event)),
    onChange(fn) { changed.add(fn); return ()=>changed.delete(fn); },
  };
})();
