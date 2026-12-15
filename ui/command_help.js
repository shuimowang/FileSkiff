// A local reference. Only example text is copied, never submitted for execution.
(() => {
  'use strict';
  const q = window.Qingyu;
  const { t } = window.FileSkiffI18n;

  function node(tag, cls, text) {
    const el = document.createElement(tag);
    if (cls) el.className = cls;
    if (text != null) el.textContent = text;
    return el;
  }
  function icon(name) {
    const el = node('span', 'icon icon-' + name);
    el.setAttribute('aria-hidden', 'true');
    return el;
  }
  function button(cls, label, glyph, click) {
    const el = node('button', cls);
    el.type = 'button';
    el.title = label;
    el.setAttribute('aria-label', label);
    if (glyph) el.append(icon(glyph));
    el.addEventListener('click', click);
    return el;
  }

  const syntax = item => item.name === 'errors' ? '--help errors' : '--' + item.name;
  const normalize = text => text.normalize('NFKC').toLowerCase().replaceAll('—', '--')
    .replace(/[-_\s]+/g, ' ').trim();
  const searchable = parts => normalize(parts.join(' '));
  function index(groups) {
    return groups.flatMap(group => group.topics.map(item => {
      const primary = searchable([item.name, syntax(item), ...item.aliases,
        ...item.variants.map(v => v.syntax)]);
      const description = searchable([item.summary, item.args, group.title,
        ...item.variants.map(v => v.summary)]);
      const errors = searchable(item.errors.map(row => [row.code, row.key, row.description].join(' ')));
      const body = searchable([primary, description, errors, item.result, ...item.notes,
        ...item.examples, ...item.pairs, ...item.conflicts, item.sample]);
      return { ...item, group:group.title, primary, description, body, errorText:errors };
    }));
  }
  function matches(items, query) {
    // Pasting an entire command should land on its verb, not every example
    // that refers to that verb. Preserve multi-word searches such as "new tab".
    const text = query.trim().replace(/^fileskiff(?:\.exe)?\s+/i, '')
      .replace(/^--help(?:\s+|=)(?=\S)/i, '');
    const key = normalize(text);
    if (!key) return items;
    const pasted = /^--([\w-]+)(?:\s+|=)/.exec(text);
    if (pasted && key !== 'query active') {
      const verb = items.find(item => [item.name, ...item.aliases].some(
        name => normalize(name) === normalize(pasted[1])));
      if (verb) return [verb];
    }
    const terms = key.split(' ');
    const exactFlag = /^--[a-z0-9-]+$/i.test(text);
    const errorCode = /^\d+$/.test(key);
    const compound = text.includes('_') || key === 'query active';
    const scores = [];
    for (const item of items) {
      if (exactFlag && !item.primary.includes(key)) continue;
      if (errorCode && !item.errors.some(r => String(r.code) === key)) continue;
      if (compound && !item.body.includes(key)) continue;
      if (!terms.every(term => item.body.includes(term))) continue;
      let rank = 5;
      if (item.name.replaceAll('-', ' ') === key ||
          item.aliases.some(a => normalize(a) === key) ||
          item.variants.some(v => normalize(v.syntax) === key) ||
          item.errors.some(r => String(r.code) === key || normalize(r.key) === key)) rank = 0;
      else if (item.primary.includes(key)) rank = 1;
      else if (item.description.includes(key) || item.errorText.includes(key)) rank = 2;
      else if (terms.every(term => item.primary.includes(term) || item.description.includes(term))) rank = 3;
      else if (item.body.includes(key)) rank = 4;
      scores.push({item, rank});
    }
    scores.sort((a, b) => a.rank - b.rank);
    return scores.map(s => s.item);
  }

  function highlight(tag, text, query) {
    const el = node(tag);
    const token = query.trim().replace(/^--/, '').toLowerCase();
    const start = token ? text.toLowerCase().indexOf(token) : -1;
    if (start < 0) el.textContent = text;
    else el.append(text.slice(0, start), node('mark', '', text.slice(start, start + token.length)),
      text.slice(start + token.length));
    return el;
  }

  function snippet(value, isJson = false) {
    const box = node('div', 'ch-snippet');
    const command = node('code');
    command.dir = 'ltr';
    if (isJson) command.textContent = value;
    else {
      // Wrap between arguments. Never separate a flag's leading dashes
      // from its name or change the literal string used for copying.
      for (const token of value.match(/"[^"]*"|\S+|\s+/g) || []) {
        if (!token.trim()) command.append(token);
        else command.append(node('span', 'ch-token', token));
      }
    }
    const label = isJson ? t('复制 JSON', 'Copy JSON') : t('复制示例', 'Copy example');
    const caption = node('span', '', t('复制', 'Copy'));
    const feedback = node('span', 'ch-copy-feedback');
    feedback.setAttribute('role', 'status');
    let timer;
    const copy = button('ch-copy', label, 'copy', async () => {
      clearTimeout(timer);
      copy.disabled = true;
      feedback.textContent = '';
      try {
        await q.rpc('copy_text', { text: value });
        if (!box.isConnected) return;
        copy.classList.add('copied');
        caption.textContent = copy.title = t('已复制', 'Copied');
        feedback.classList.remove('failed');
        feedback.textContent = caption.textContent;
        timer = setTimeout(() => {
          copy.classList.remove('copied');
          caption.textContent = t('复制', 'Copy');
          feedback.textContent = '';
          copy.title = label;
        }, 1600);
      } catch (error) {
        copy.classList.remove('copied');
        copy.title = label;
        caption.textContent = t('复制', 'Copy');
        feedback.classList.add('failed');
        feedback.textContent = error.message;
      } finally {
        copy.disabled = false;
      }
    });
    copy.append(caption);
    box.append(command, copy, feedback);
    return box;
  }

  function explanation(text, cls = '') {
    const p = node('p', cls);
    for (const part of text.split(/(--[a-z]+(?:-[a-z]+)*)/g)) {
      p.append(part.startsWith('--') ? node('code', '', part) : part);
    }
    return p;
  }

  function renderDetails(host, topic, follow, previous, restore, term) {
    const section = node('article', 'ch-article');
    const heading = node('div', 'ch-heading');
    const title = node('h2', 'ch-name', syntax(topic));
    if (topic.args) title.append(node('span', 'ch-args', ' ' + topic.args));
    title.id = 'commandTopic';
    heading.append(title);
    if (previous) {
      const label = syntax(previous);
      const back = button('ch-previous', t('返回', 'Back') + ' · ' + label, 'back', restore);
      back.append(node('code', '', label));
      heading.append(back);
    }
    section.append(heading, node('p', 'ch-summary', topic.summary));
    for (const v of topic.variants) {
      const row = node('p', 'ch-variant');
      row.append(node('code', '', v.syntax), node('span', '', v.summary));
      section.append(row);
    }
    const subtitle = label => section.append(node('h3', '', label));
    const options = (label, values, style) => {
      if (!values.length) return;
      const row = node('div', 'ch-options ' + style);
      const tags = node('div', 'ch-tags');
      for (const flag of values) {
        if (style === 'aliases') {
          tags.append(node('code', '', flag));
        } else {
          const tag = button('ch-flag', flag, '', () => follow(flag.slice(2)));
          tag.textContent = flag;
          tags.append(tag);
        }
      }
      row.append(node('span', 'ch-label', label), tags);
      section.append(row);
    };
    options(t('别名', 'Aliases'), topic.aliases, 'aliases');
    subtitle(t('示例', 'Examples'));
    for (const example of topic.examples) section.append(snippet(example));
    options(t('可搭配', 'Combine with'), topic.pairs, 'pairs');
    options(t('互斥选项', 'Conflicts with'), topic.conflicts, 'conflicts');
    if (topic.errors.length) {
      const table = node('table', 'ch-errors');
      table.setAttribute('aria-label', t('退出码', 'Exit codes'));
      const needle = normalize(term);
      let hit;
      for (const {code, key, description} of topic.errors) {
        const row = table.insertRow();
        const label = node('th', '', code);
        label.scope = 'row';
        row.append(label, node('td', '', key), node('td', '', description));
        if (needle && (String(code) === needle || normalize(key) === needle ||
            normalize(description).includes(needle))) {
          row.className = 'ch-error-match';
          hit ||= row;
        }
      }
      section.append(table);
      if (hit) requestAnimationFrame(() => {
        if (hit.isConnected) hit.scrollIntoView({block:'nearest'});
      });
    }
    if (topic.notes.length) {
      const note = node('div', 'ch-notes');
      note.append(icon('info'));
      const body = node('div');
      for (const text of topic.notes) body.append(explanation(text));
      note.append(body);
      section.append(note);
    }
    if (topic.result) {
      subtitle(t('返回结果', 'Result'));
      section.append(explanation(topic.result, 'ch-result'));
    }
    if (topic.sample) {
      subtitle(t('返回示例（节选）', 'Sample response (excerpt)'));
      section.append(snippet(topic.sample, true));
    }
    host.setAttribute('aria-labelledby', title.id);
    host.replaceChildren(section);
    host.scrollTop = 0;
  }

  function mount(dialog, initial, back, close) {
    const view = node('section', 'ch-view');
    view.id = 'commandHelp';
    const head = node('header', 'ch-header');
    const exit = button('icon-button', t('返回系统集成', 'Back to system integration'), 'back', back);
    exit.id = 'commandHelpBack';
    const title = node('h2', '', t('命令帮助', 'Command help'));
    title.id = 'commandHelpTitle';
    const search = node('div', 'ch-search');
    const input = node('input');
    input.type = 'text';
    input.id = 'commandHelpSearch';
    input.autocomplete = 'off';
    input.spellcheck = false;
    input.placeholder = t('搜索命令、用途或错误码', 'Search commands, usage or error codes');
    input.setAttribute('aria-label', input.placeholder);
    input.setAttribute('role', 'combobox');
    input.setAttribute('aria-expanded', 'true');
    input.setAttribute('aria-autocomplete', 'list');
    const clear = button('icon-button', t('清除搜索', 'Clear search'), 'close', clearSearch);
    clear.hidden = true;
    const key = node('kbd', '', 'Ctrl+F');
    search.append(icon('search'), input, key, clear);
    const dismiss = button('icon-button', t('关闭设置', 'Close settings'), 'close', close);
    dismiss.id = 'commandHelpClose';
    head.append(exit, title, search, dismiss);
    const list = node('div', 'ch-list');
    list.id = 'commandHelpList';
    list.setAttribute('role', 'listbox');
    list.setAttribute('aria-label', t('命令帮助', 'Command help'));
    input.setAttribute('aria-controls', list.id);
    const details = node('div', 'ch-details');
    details.id = 'commandHelpDetail';
    details.setAttribute('role', 'region');
    details.tabIndex = 0;
    const message = node('div', 'ch-message', t('加载中…', 'Loading…'));
    message.setAttribute('role', 'status');
    view.append(head, list, details, message);
    dialog.append(view);
    input.focus();
    let items = [], found = [], current, loaded = false;
    const trail = [];
    const rows = new Map();
    const moveFocus = () => input.focus({ preventScroll: true });

    function show(item, scroll = true) {
      if (!item) return;
      const old = rows.get(current?.name);
      if (old) {
        old.setAttribute('aria-selected', 'false');
        old.tabIndex = -1;
      }
      current = item;
      const row = rows.get(item.name);
      row.setAttribute('aria-selected', 'true');
      row.tabIndex = 0;
      input.setAttribute('aria-activedescendant', row.id);
      if (scroll) row.scrollIntoView({ block:'nearest' });
      renderDetails(details, item, follow, trail.at(-1)?.item, restore, input.value);
    }
    function follow(name) {
      const item = items.find(t => t.name === name);
      if (!item || item === current) return;
      trail.push({ item:current, query:input.value, list:list.scrollTop, detail:details.scrollTop });
      if (trail.length > 32) trail.shift();
      if (!rows.has(name)) {
        input.value = '';
        filter(item);
      } else show(item);
      details.focus({ preventScroll:true });
    }
    function restore() {
      const last = trail.pop();
      if (!last) return back();
      input.value = last.query;
      filter(last.item);
      list.scrollTop = last.list;
      details.scrollTop = last.detail;
      details.focus({ preventScroll:true });
    }

    function filter(preferred) {
      key.hidden = !!input.value;
      clear.hidden = !input.value;
      if (!loaded) return;
      const query = input.value.trim();
      found = matches(items, query);
      const fragment = document.createDocumentFragment();
      rows.clear();
      let heading = '';
      if (query) {
        const count = node('div', 'ch-group', t('搜索结果', 'Search results'));
        count.append(node('span', '', found.length));
        fragment.append(count);
      }
      for (const item of found) {
        if (!query && heading !== item.group) {
          heading = item.group;
          fragment.append(node('div', 'ch-group', heading));
        }
        const el = node('button', 'ch-item');
        el.type = 'button';
        el.id = 'cmd-topic-' + item.name;
        el.title = syntax(item) + ' · ' + item.summary;
        el.setAttribute('role', 'option');
        el.setAttribute('aria-selected', 'false');
        el.tabIndex = -1;
        el.append(highlight('code', syntax(item), query), highlight('span', item.summary, query));
        el.addEventListener('click', () => {
          if (item !== current) {
            trail.length = 0;
            show(item);
          }
        });
        fragment.append(el);
        rows.set(item.name, el);
      }
      list.replaceChildren(fragment);
      list.scrollTop = 0;
      if (found.length) {
        show(preferred && rows.has(preferred.name) ? preferred : found[0]);
      } else {
        current = undefined;
        input.removeAttribute('aria-activedescendant');
        details.removeAttribute('aria-labelledby');
        const empty = node('div', 'ch-empty');
        empty.setAttribute('role', 'status');
        empty.append(icon('search'), node('h3', '', t('没有匹配项', 'No matches')),
          node('p', '', t('试试更短的关键词，或清除搜索。', 'Try fewer words or clear the search.')));
        const reset = button('ch-reset', clear.title, '', clearSearch);
        reset.textContent = clear.title;
        empty.append(reset);
        details.replaceChildren(empty);
      }
    }

    function cancel() {
      if (input.value) clearSearch();
      else back();
    }
    function clearSearch() {
      input.value = '';
      trail.length = 0;
      filter(current);
      moveFocus();
    }
    input.addEventListener('input', () => {
      trail.length = 0;
      filter();
    });
    view.addEventListener('keydown', event => {
      if (event.isComposing || event.keyCode === 229) return;
      // A second native dialog cancel may be non-cancelable in WebView2.
      // Handle Esc while this page is active, before it reaches the dialog.
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        if (!event.repeat) cancel();
        return;
      }
      if (event.ctrlKey && !event.altKey && event.key.toLowerCase() === 'f') {
        event.preventDefault();
        moveFocus();
        input.select();
        return;
      }
      if (event.altKey && event.key === 'ArrowLeft') {
        event.preventDefault();
        restore();
        return;
      }
      const typing = event.target === input;
      if ((!typing && !list.contains(event.target)) || !found.length) return;
      if (event.key === 'Enter') {
        event.preventDefault();
        details.querySelector('.ch-copy')?.focus();
        return;
      }
      let index = found.indexOf(current);
      if (event.key === 'ArrowDown') index++;
      else if (event.key === 'ArrowUp') index--;
      else if (!typing && event.key === 'Home') index = 0;
      else if (!typing && event.key === 'End') index = found.length - 1;
      else return;
      event.preventDefault();
      trail.length = 0;
      show(found[Math.max(0, Math.min(index, found.length - 1))]);
      if (!typing) rows.get(current.name).focus({ preventScroll:true });
    });

    async function load() {
      message.textContent = t('加载中…', 'Loading…');
      try {
        const data = await q.rpc('command_help');
        if (!view.isConnected) return;
        items = index(data.groups);
        loaded = true;
        message.hidden = true;
        message.textContent = '';
        filter(input.value ? null : items.find(t => t.name === initial));
      } catch (error) {
        if (!view.isConnected) return;
        const retry = button('ch-reset', t('重试', 'Retry'), '', load);
        retry.textContent = retry.title;
        message.hidden = false;
        message.replaceChildren(node('p', '', error.message), retry);
      }
    }
    load();
    return {
      cancel,
      remove() { view.remove(); },
    };
  }

  window.FileSkiffCommandHelp = { mount };
})();
