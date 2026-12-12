(() => {
  'use strict';
  const q = window.Qingyu;
  const { t, quantity } = window.FileSkiffI18n;
  const rpc = (action, args = {}) => q.rpc('lan', { action, ...args });
  const active = state => ['waiting', 'connecting', 'confirm', 'awaiting', 'transferring'].includes(state.phase);
  const isFinished = state => ['done', 'error', 'cancelled'].includes(state.phase);
  const count = n => quantity(n, 'file');
  const node = (tag, cls, text) => {
    const el = document.createElement(tag);
    if (cls) el.className = cls;
    if (text != null) el.textContent = text;
    return el;
  };
  function icon(name) {
    const span = node('span', 'icon icon-' + name);
    span.setAttribute('aria-hidden', 'true');
    return span;
  }
  function button(id, label, click, glyph, cls) {
    const el = node('button', cls);
    el.type = 'button';
    if (id) el.id = id;
    if (glyph) el.append(icon(glyph));
    if (label) el.append(label);
    el.addEventListener('click', click);
    return el;
  }
  function iconButton(id, name, label, click) {
    const el = button(id, '', click, name, 'icon-button');
    el.title = label;
    el.setAttribute('aria-label', label);
    return el;
  }
  function field(id, title, value, placeholder) {
    const label = node('label', 'lan-field', title);
    const input = node('input');
    input.id = id;
    input.type = 'text';
    input.value = value;
    input.autocomplete = 'off';
    input.spellcheck = false;
    input.placeholder = placeholder;
    label.append(input);
    return { label, input };
  }

  const dialog = node('dialog', 'dialog lan-dialog');
  dialog.id = 'lanDialog';
  dialog.setAttribute('aria-labelledby', 'lanTitle');
  document.body.append(dialog);
  const header = node('header', 'lan-header');
  const title = node('h2');
  title.id = 'lanTitle';
  const host = node('span', 'lan-host');
  const close = iconButton('lanClose', 'close', '', () => dialog.close());
  const setup = button('lanPhoneSetup', '', () => window.FileSkiffSettings.show('phone'), 'lan-phone', 'lan-link');
  const setupLabel = node('span');
  setup.append(setupLabel);
  setup.hidden = true;
  header.append(icon('lan'), title, host, setup, close);
  const content = node('div', 'lan-content');
  const tabs = node('div', 'lan-tabs');
  tabs.setAttribute('role', 'group');
  const body = node('div', 'lan-body');
  const footer = node('footer', 'lan-footer');
  const status = node('div', 'lan-status');
  status.id = 'lanStatus';
  status.setAttribute('role', 'status');
  const controls = node('div', 'lan-actions');
  content.append(tabs, body);
  footer.append(status, controls);
  dialog.append(header, content, footer);

  let snapshot = { phase: 'idle', files: [] };
  let mode = 'send', selection = [], folder = '', address = '', code = '';
  let shelfRevision = null;
  let busy = false, epoch = 0, pollTimer, nearby;
  let progressRows = [], progressBar, counter, countdown;
  let alertPending = false, dismissed = 0;

  function feedback(text, error = false) {
    status.classList.toggle('error', error);
    status.textContent = text || '';
  }
  function lock(locked) {
    busy = locked;
    setup.disabled = locked;
    content.inert = controls.inert = locked;
    dialog.setAttribute('aria-busy', String(locked));
  }
  function action(id, label, click, primary = false, glyph) {
    const el = button(id, label, click, glyph, primary ? 'primary' : '');
    controls.append(el);
    return el;
  }
  async function copy(text, el) {
    try {
      await q.rpc('copy_text', { text });
      if (!el.isConnected) return;
      el.classList.add('copied');
      el.title = t('已复制', 'Copied');
      setTimeout(() => {
        el.classList.remove('copied');
        el.title = el.getAttribute('aria-label');
      }, 1500);
    } catch (error) { feedback(error.message, true); }
  }
  function copyButton(text, label) {
    const el = iconButton('', 'copy', label, () => copy(text, el));
    return el;
  }

  // Each item carries its own shelf ID. Removing a draft row, switching
  // routes or retrying never changes the original shelf or reorders its IDs.
  function outgoing() {
    const args = { paths: selection.map(file => file.path) };
    if (shelfRevision !== null) {
      args.shelf = { revision: shelfRevision, ids: selection.map(file => file.shelfId) };
    }
    return args;
  }

  function fileProblem(file, link) {
    if (file.isDir) return t('请先压缩文件夹', 'Compress the folder first');
    if (link) {
      if (file.size > 256 * 1024 * 1024) return t('超过 256 MiB', 'Over 256 MiB');
      if (file.name.length > 120) return t('文件名过长', 'Name too long');
    }
    return '';
  }

  function fileList(files, draft = false, link = false) {
    const section = node('section', 'lan-files');
    const summary = node('div', 'lan-summary');
    const total = files.reduce((sum, file) => sum + (file.size || 0), 0);
    summary.append(node('strong', '', count(files.length)), node('span', '', q.formatSize(total)));
    const list = node('ul', 'lan-file-list');
    list.tabIndex = 0;
    list.setAttribute('aria-label', t('文件清单', 'Files'));
    // Only distinguish colliding draft names locally. The receiver is never
    // shown the sender's folders or the shelf IDs.
    const counts = new Map();
    const parentLabel = file => q.basename(q.parentOf(file.path)) + '\\' + file.name;
    if (draft && shelfRevision !== null) {
      for (const file of files) {
        for (const key of [file.name.toLowerCase(), parentLabel(file).toLowerCase()]) {
          counts.set(key, (counts.get(key) || 0) + 1);
        }
      }
    }
    progressRows = [];
    for (const file of files) {
      const row = node('li', 'lan-file');
      let label = file.name;
      if (counts.get(label.toLowerCase()) > 1) {
        label = parentLabel(file);
        if (counts.get(label.toLowerCase()) > 1) label = file.path;
      }
      const name = node('span', 'lan-filename', label);
      name.title = file.path || file.name;
      const size = node('span', 'lan-bytes', file.isDir ? '' : q.formatSize(file.size));
      const state = node('span', 'lan-file-state', draft ? fileProblem(file, link) : '');
      row.append(icon(file.isDir ? 'folder' : 'lan-file'), name, size, state);
      if (draft) {
        if (state.textContent) row.classList.add('invalid');
        const remove = iconButton('', 'close', t('移除 ', 'Remove ') + label, () => {
          const offset = list.scrollTop;
          selection = selection.filter(item => item !== file);
          render();
          const current = body.querySelector('.lan-file-list');
          if (current) current.scrollTop = offset;
        });
        row.append(remove);
      } else {
        progressRows.push({ row, name, state });
      }
      list.append(row);
    }
    section.append(summary, list);
    body.append(section);
  }

  function draftList(link = false) {
    if (!selection.length) {
      body.append(node('p', 'lan-hint', t('请在文件列表中选中要发送的文件，再打开「局域网互传」。',
        'Select files in the file list, then reopen LAN transfer.')));
      return false;
    }
    const limit = link ? 32 : 128;
    if (selection.length > limit) {
      if (shelfRevision !== null) fileList(selection, true, link);
      feedback(t('一次最多发送 ' + limit + ' 个文件，请分批选择。', 'Select up to ' + limit + ' files at a time.'), true);
      return false;
    }
    fileList(selection, true, link);
    if (selection.some(file => fileProblem(file, link))) {
      feedback(selection.some(file => file.isDir)
        ? t('请先压缩文件夹，或将其从清单移除。', 'Compress folders first or remove them from the list.')
        : t('请移除不符合要求的文件。', 'Remove the files marked in the list.'), true);
      return false;
    }
    return true;
  }

  function sendForm() {
    if (!selection.length || selection.length > 128) {
      draftList();
      action('lanReturn', t('返回选择', 'Back to files'), () => dialog.close(), true);
      return;
    }
    const caption = node('div', 'lan-section-title');
    const peers = node('div', 'lan-peers');
    peers.id = 'lanDeviceList';
    const find = button('lanDiscover', t('刷新', 'Refresh'), discover, 'refresh', 'lan-link');
    caption.append(node('strong', '', t('附近的接收端', 'Nearby receivers')), find);
    const target = field('lanAddress', t('接收地址', 'Receiver address'), address, t('IP 地址:端口', 'IP address:port'));
    const pin = field('lanCode', t('接收码', 'Receive code'), code, t('6 位数字', '6 digits'));
    target.input.maxLength = 64;
    pin.input.inputMode = 'numeric';
    pin.input.className = 'lan-pin';
    const fields = node('div', 'lan-fields');
    fields.append(target.label, pin.label);
    body.append(caption, peers, fields);
    const valid = draftList();
    if (valid) feedback(t('请在对方电脑的青屿中选择「电脑接收」并开启接收。',
      'Open FileSkiff on the other PC and start receiving.'));
    const send = action('lanSend', t('发送请求', 'Request transfer'), () => {
      if (!send.disabled && !busy) run('send', { ...outgoing(), address, code });
    }, true, 'lan-send');
    function update() {
      address = target.input.value.trim();
      code = pin.input.value.replace(/\D/g, '').slice(0, 6);
      if (pin.input.value !== code) pin.input.value = code;
      send.disabled = !valid || !address || code.length !== 6;
      for (const peer of peers.children) {
        if (peer.dataset.address) peer.setAttribute('aria-pressed', String(address === peer.dataset.address));
      }
    }
    for (const input of [target.input, pin.input]) {
      input.addEventListener('input', update);
      input.addEventListener('keydown', event => {
        if (event.isComposing || event.key !== 'Enter') return;
        event.preventDefault();
        if (input === target.input) pin.input.focus();
        else send.click();
      });
    }
    async function discover(event) {
      if (find.disabled) return;
      // Removing a draft row or changing tabs should not send another discovery packet.
      if (event || !nearby) nearby = rpc('discover');
      find.disabled = true;
      peers.replaceChildren(node('span', 'lan-muted', t('正在查找…', 'Searching…')));
      try {
        const devices = await nearby;
        if (!peers.isConnected || !dialog.open) return;
        peers.replaceChildren();
        for (const device of devices) {
          const control = button('', '', () => {
            target.input.value = device.address;
            update();
            pin.input.focus();
          }, 'monitor', 'lan-peer');
          control.dataset.address = device.address;
          const label = node('span', 'lan-peer-name', device.name);
          control.title = device.name + ' · ' + (device.addresses || [device.address]).join(' / ');
          control.append(label, node('span', 'lan-peer-address', device.address));
          peers.append(control);
        }
        if (!devices.length) peers.append(node('span', 'lan-muted', t(
          '未发现接收端，可手动输入对方显示的地址。', 'No receivers found. Enter the address shown on the other PC.')));
        update();
      } catch (error) {
        if (peers.isConnected) peers.replaceChildren(node('span', 'lan-muted', error.message));
      } finally { find.disabled = false; }
    }
    update();
    discover();
  }

  function receiveForm() {
    body.append(node('p', 'lan-hint', t(
      '开启后，将接收地址和六位码告诉发送方。你确认文件清单后才会接收。',
      'Share the address and six-digit code with the sender. Review the file list before accepting.')));
    const dest = field('lanFolder', t('保存到', 'Save to'), folder, t('选择接收目录', 'Choose a destination'));
    const current = q.activePane()?.path;
    function setFolder(value) {
      if (value) folder = dest.input.value = value;
      start.disabled = !folder;
    }
    const here = button('lanHere', t('当前目录', 'Current folder'), () => setFolder(current));
    here.disabled = !current;
    const choose = button('lanChoose', t('浏览…', 'Browse…'), async () => {
      lock(true);
      try { setFolder(await q.rpc('pick_folder', { path: folder })); }
      catch (error) { feedback(error.message, true); }
      finally { lock(false); }
    });
    const row = node('div', 'lan-destination');
    row.append(dest.label, here, choose);
    body.append(row);
    feedback(t('接收码有效期 3 分钟。', 'The code is valid for 3 minutes.'));
    const start = action('lanReceive', t('开启接收', 'Start receiving'), () => run('receive', { folder }), true, 'lan-receive');
    dest.input.addEventListener('input', () => {
      folder = dest.input.value.trim();
      start.disabled = !folder;
    });
    start.disabled = !folder;
  }

  const guid = /^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$/i;
  function actionId(raw) {
    if (typeof raw !== 'string') return '';
    let id = raw.trim();
    if (/^https?:\/\//i.test(id)) {
      try {
        const url = new URL(id);
        if (!['getquicker.net', 'www.getquicker.net'].includes(url.hostname) ||
            url.username || url.password || url.port || !/^\/sharedaction\/?$/i.test(url.pathname)) return '';
        const codes = [...url.searchParams].filter(([key]) => key.toLowerCase() === 'code');
        if (codes.length !== 1) return '';
        id = codes[0][1];
      } catch { return ''; }
    }
    if (id.startsWith('{') && id.endsWith('}')) id = id.slice(1, -1);
    return guid.test(id) && /[1-9a-f]/i.test(id) ? id.toLowerCase() : '';
  }

  function phoneRoute(direction) {
    const stored = q.state.prefs.phone?.[direction];
    const formats = direction === 'send' ? ['paths', 'json'] : ['none', 'folder'];
    // Installation channel supplies a default only. It is not a probe for
    // Quicker, and never overwrites the user's saved choice for either route.
    const fallback = q.state.about?.managed && !stored ? 'link' : 'off';
    return {
      provider: ['link', 'custom', 'off'].includes(stored?.provider) ? stored.provider : fallback,
      id: actionId(stored?.id),
      format: formats.includes(stored?.format) ? stored.format : formats[0],
    };
  }

  function canSendToPhone() {
    const route = phoneRoute('send');
    return route.provider === 'link' || (route.provider === 'custom' && !!route.id);
  }

  function mountPhone(host, changed) {
    const panel = node('section', 'lan-settings');
    panel.id = 'lanSettings';
    const main = node('div', 'lan-body');
    main.append(node('p', 'lan-hint', t(
      '手机互传为可选功能。电脑之间可直接传输。连接 Android 手机需使用 Quicker 和 Quicker Link，也可选择受信任的自定义 Quicker 动作。',
      'Phone transfers are optional. PCs can transfer files directly. For Android, use Quicker with Quicker Link or choose a trusted custom Quicker action.')));
    const trust = node('p', 'lan-muted', t(
      '只绑定已安装且信任的 Quicker 动作。保存设置不会执行动作，点击收发按钮后才会运行。',
      'Choose only installed Quicker actions you trust. Actions run when you click a transfer button.'));
    main.append(trust);
    function choice(id, label, options, value) {
      const row = node('label', 'lan-choice', label);
      const select = node('select');
      select.id = id;
      options.forEach(([key, text]) => select.append(new Option(text, key)));
      select.value = value;
      row.append(select);
      return { row, select };
    }
    function editor(direction) {
      const sending = direction === 'send';
      const prefix = sending ? 'lanSend' : 'lanReceive';
      const current = phoneRoute(direction);
      const section = node('section', 'lan-route');
      const provider = choice(prefix + 'Provider', sending ? t('发送到手机', 'Send to phone') : t('从手机接收', 'Receive from phone'), [
        ['link', q.state.about?.managed ? t('Quicker Link（默认）', 'Quicker Link (default)') : 'Quicker Link'],
        ['custom', t('自定义 Quicker 动作', 'Custom Quicker action')],
        ['off', t('关闭', 'Off')],
      ], current.provider);
      const hint = node('div', 'lan-muted', sending
        ? t('加入 Quicker Link 待发送列表，在那里确认发送。', 'Queue the files in Quicker Link for review before sending.')
        : t('打开 Quicker Link 配对页，查看或设置接收目录。', 'Open Quicker Link pairing to view or choose the save location.'));
      const custom = node('div', 'lan-custom');
      const identifier = field(prefix + 'Id', t('动作 ID 或分享链接', 'Action ID or share link'), current.id,
        t('本地动作 GUID、分享 GUID 或 Quicker 分享链接', 'Local GUID, share GUID or Quicker share link'));
      const format = choice(prefix + 'Format', t('传入参数', 'Parameter'), sending ? [
        ['paths', t('完整路径，每行一个', 'Full paths, one per line')],
        ['json', t('JSON 字符串数组', 'JSON array of paths')],
      ] : [
        ['none', t('不传参数', 'No parameter')],
        ['folder', t('当前目录的完整路径', 'Current folder path')],
      ], current.format);
      custom.append(identifier.label, format.row);
      function update() {
        hint.hidden = provider.select.value !== 'link';
        custom.hidden = provider.select.value !== 'custom';
        trust.hidden = !main.querySelector('.lan-custom:not([hidden])');
        identifier.input.removeAttribute('aria-invalid');
        message.textContent = '';
      }
      provider.select.addEventListener('change', update);
      identifier.input.addEventListener('input', update);
      section.append(provider.row, hint, custom);
      main.append(section);
      update();
      return () => {
        const id = actionId(identifier.input.value);
        if (provider.select.value === 'custom' && !id) {
          message.textContent = t('请填写有效的动作 GUID 或 Quicker 分享链接。',
            'Enter a valid action GUID or Quicker share link.');
          identifier.input.setAttribute('aria-invalid', 'true');
          identifier.input.focus();
          return null;
        }
        return { provider: provider.select.value, id, format: format.select.value };
      };
    }
    const message = node('div', 'lan-status error');
    message.setAttribute('role', 'alert');
    const send = editor('send'), receive = editor('receive');
    panel.append(main, message);
    host.append(panel);
    const signature = () => JSON.stringify([...panel.querySelectorAll('input,select')].map(el => el.value));
    let baseline = signature();
    const dirty = () => signature() !== baseline;
    for (const event of ['input', 'change']) panel.addEventListener(event, () => changed(dirty()));
    return {
      dirty,
      async save() {
        const outgoing = send();
        if (!outgoing) return false;
        const incoming = receive();
        if (!incoming) return false;
        const previous = q.state.prefs.phone;
        q.state.prefs.phone = { send: outgoing, receive: incoming };
        try {
          await q.saveNow({ propagateError: true });
        } catch (error) {
          q.state.prefs.phone = previous;
          message.textContent = error.message;
          return false;
        }
        baseline = signature();
        changed(false);
        if (dialog.open && snapshot.phase === 'idle' && !busy) render();
        return true;
      },
    };
  }

  function customRoute(route, direction, request) {
    const sending = direction === 'send';
    const line = node('section', 'lan-route');
    const detail = node('div', 'lan-section-title');
    detail.append(node('strong', '', sending ? t('发送到手机', 'Send to phone') : t('从手机接收', 'Receive from phone')),
      node('span', 'lan-muted', route.id || t('请设置动作 ID', 'Set an action ID')));
    line.append(detail);
    const argument = sending
      ? (route.format === 'json' ? JSON.stringify(request.paths) : request.paths.join('\r\n'))
      : request.folder;
    if (argument) {
      const preview = node('pre', 'lan-argument', argument);
      preview.tabIndex = 0;
      preview.setAttribute('aria-label', t('传给动作的参数', 'Action parameter'));
      line.append(preview);
    } else {
      line.append(node('div', 'lan-muted', sending
        ? t('先在文件列表选中文件，再打开互传。', 'Select files before opening Transfer.')
        : (route.format === 'none' ? t('不传参数', 'No parameter') : t('当前目录不可用', 'No folder available'))));
    }
    body.append(line);
  }

  async function runCustom(request) {
    if (busy) return;
    lock(true);
    try {
      const reply = await rpc('custom', request);
      if (!reply?.ok) throw new Error(t('无法启动动作。', 'Could not start the action.'));
      dialog.close();
      q.toast(t('已启动自定义动作，请在动作中确认传输结果。', 'Action started. Check the transfer result in Quicker.'));
    } catch (error) { feedback(error.message, true); }
    finally { lock(false); }
  }

  function phoneForm() {
    const send = phoneRoute('send'), receive = phoneRoute('receive');
    const link = send.provider === 'link' || receive.provider === 'link';
    const custom = send.provider === 'custom' || receive.provider === 'custom';
    const intro = node('div', 'lan-phone');
    const text = node('div');
    const heading = node('div', 'lan-section-title');
    heading.append(node('strong', '', link && !custom ? 'Quicker Link' : t('手机互传', 'Phone transfers')),
      button('lanPhoneSettings', t('设置', 'Settings'), () => window.FileSkiffSettings.show('phone'), 'settings', 'lan-link'));
    text.append(heading);
    if (send.provider === 'link') text.append(node('p', 'lan-hint', t(
      '在 Quicker Link 中确认发送。所有已连接的手机都可接收，请先核对设备。',
      'Confirm in Quicker Link after checking devices. Any connected phone can accept the offer.')));
    if (receive.provider === 'link') text.append(node('p', 'lan-hint', t(
      '同一局域网内扫码配对。在 Android 分享菜单选择 Quicker Link 传回电脑，保存位置见配对页。',
      'Pair on the same LAN. Choose Quicker Link in the Android share menu to send to this PC. The pairing screen shows the save location.')));
    if (!link && !custom) text.append(node('p', 'lan-hint', t('已关闭手机收发，可在设置中启用。', 'Phone transfers are off. Enable them in Settings.')));
    intro.append(icon('lan-phone'), text);
    body.append(intro);
    const ready = send.provider !== 'off' && selection.length > 0 && draftList(send.provider === 'link');
    if (link) action('lanPhoneHelp', t('安装动作', 'Get action'), () => handoff('phone_help'), false, 'external');
    if (send.provider === 'custom') {
      const request = { id: send.id, format: send.format, direction: 'send', folder: '',
        ...(ready ? outgoing() : { paths: [] }) };
      customRoute(send, 'send', request);
      if (selection.length) {
        const run = action('lanCustomSend', t('运行发送动作', 'Run send action'), () => runCustom(request), true, 'lan-send');
        run.disabled = !send.id || !ready;
      }
    }
    if (receive.provider === 'custom') {
      const request = { id: receive.id, format: receive.format, direction: 'receive', paths: [],
        folder: receive.format === 'folder' ? q.activePane()?.path || '' : '' };
      customRoute(receive, 'receive', request);
      const run = action('lanCustomReceive', t('运行接收动作', 'Run receive action'), () => runCustom(request), !ready, 'lan-receive');
      run.disabled = !receive.id || (receive.format === 'folder' && !request.folder);
    } else if (receive.provider === 'link') {
      action('lanPair', t('接收与配对', 'Receive & pair'), () => handoff('phone', { paths: [] }), !selection.length || send.provider === 'off');
    }
    if (send.provider === 'link' && selection.length) {
      const hand = action('lanPhone', t('加入发送队列', 'Queue files'),
        () => handoff('phone', outgoing()), true, 'lan-send');
      hand.disabled = !ready;
    }
    if (!controls.children.length) action('lanReturn', t('返回', 'Back'), () => dialog.close(), true);
    if (!status.textContent) {
      if (custom) feedback(t('青屿只启动自定义动作，无法确认文件是否送达。', 'Custom actions do not report delivery to FileSkiff.'));
      else if (send.provider === 'link') feedback(t('需安装 Quicker 和 Quicker Link 动作。每批最多 32 个，单个上限 256 MiB。',
        'Requires Quicker and Quicker Link. Up to 32 files, 256 MiB each.'));
      else if (link) feedback(t('需安装 Quicker 和 Quicker Link 动作。', 'Requires Quicker and Quicker Link.'));
    }
  }
  async function handoff(action, args = {}) {
    if (busy) return;
    lock(true);
    try {
      const reply = await rpc(action, args);
      if (action === 'phone') {
        if (!reply?.ok) throw new Error(t('无法打开 Quicker Link。', 'Could not open Quicker Link.'));
        dialog.close();
        if (!args.paths.length) q.toast(t('已打开 Quicker Link 配对页。', 'Opened Quicker Link pairing.'));
        else if (reply.count) q.toast(t(
          '已加入 {files}，请在 Quicker Link 中确认发送。',
          'Added {files}. Confirm the transfer in Quicker Link.', {files:count(reply.count)}));
        else q.toast(t('文件已在列表中，请在 Quicker Link 中确认发送。',
          'Files already listed. Confirm the transfer in Quicker Link.'));
      }
    } catch (error) { feedback(error.message, true); }
    finally { lock(false); }
  }

  function updateClock() {
    const seconds = Math.max(0, Math.ceil((snapshot.expiresAt - Date.now()) / 1000));
    countdown.textContent = t('剩余 ', 'Expires in ') + Math.floor(seconds / 60) + ':' + String(seconds % 60).padStart(2, '0');
  }
  function waiting() {
    const ticket = node('div', 'lan-ticket');
    const code = node('strong', 'lan-invite', snapshot.code);
    code.id = 'lanInviteCode';
    countdown = node('span', 'lan-expiry');
    ticket.append(node('span', '', t('接收码', 'Receive code')), code, countdown);
    const endpoints = node('div', 'lan-endpoints');
    endpoints.id = 'lanEndpoints';
    for (const address of snapshot.addresses) {
      const endpoint = node('div', 'lan-endpoint');
      endpoint.dataset.address = address;
      endpoint.append(node('span', '', address), copyButton(address, t('复制地址', 'Copy address')));
      endpoints.append(endpoint);
    }
    body.append(ticket, node('strong', 'lan-address-caption', t('接收地址', 'Receiver address')), endpoints);
    body.append(destination());
    feedback(snapshot.message || t('等待发送方连接。只将接收码告诉你认识的人。', 'Waiting for a sender. Share this code only with someone you trust.'));
    action('lanCancel', t('停止接收', 'Stop receiving'), () => run('cancel', { id: snapshot.id }));
    updateClock();
  }

  function destination() {
    const box = node('div', 'lan-location');
    box.title = snapshot.folder;
    box.append(icon('folder'), node('span', '', snapshot.folder));
    return box;
  }

  function transfer() {
    const { phase, files, role, id, peer, peerAddress, message } = snapshot;
    const receive = role === 'receive';
    const headings = {
      confirm: t('确认接收文件', 'Review incoming files'),
      connecting: t('正在连接…', 'Connecting…'),
      awaiting: t('等待对方确认', 'Waiting for approval'),
      transferring: receive ? t('正在接收', 'Receiving') : t('正在发送', 'Sending'),
      done: receive ? t('接收完成', 'Received') : t('发送完成', 'Sent'),
      error: t('传输失败', 'Transfer failed'),
      cancelled: t('传输已取消', 'Transfer cancelled'),
    };
    const section = node('div', 'lan-transfer');
    section.append(node('strong', '', headings[phase]));
    if (peer || peerAddress) {
      const device = node('span', 'lan-sender', [peer, peerAddress].filter(Boolean).join(' · '));
      device.title = device.textContent;
      section.append(device);
    }
    if (phase === 'confirm' && snapshot.expiresAt) {
      countdown = node('span', 'lan-expiry');
      section.append(countdown);
    }
    body.append(section);
    if (receive && snapshot.folder) body.append(destination());
    if (files.length) fileList(files);
    if (phase === 'transferring') {
      progressBar = node('progress', 'lan-progress');
      progressBar.max = 1;
      progressBar.setAttribute('aria-label', headings[phase]);
      counter = node('span', 'lan-counter');
      body.append(progressBar, counter);
    }
    if (phase === 'confirm') {
      feedback(t('请核对发送方和文件清单。', 'Check the sender and files before accepting.'));
      action('lanReject', t('拒绝', 'Decline'), () => run('reject', { id }));
      action('lanAccept', t('接收', 'Accept'), () => run('accept', { id }), true, 'lan-receive');
    } else if (active(snapshot)) {
      feedback(t('关闭面板后传输仍会继续。', 'Transfers continue when this panel is closed.'));
      action('lanCancel', t('取消传输', 'Cancel transfer'), () => run('cancel', { id }));
    } else {
      const received = files.filter(f => f.saved).length;
      feedback(message || t('已保存 {files}', '{files} saved', {files:count(received)}), phase === 'error');
      if (receive && received) action('lanOpenFolder', t('打开接收目录', 'Open folder'), () => {
        const path = snapshot.folder;
        dialog.close();
        if (q.same(q.activePane()?.path, path)) q.refresh(true);
        else q.addTab(path);
      }, false, 'folder');
      action('lanReset', phase === 'done' ? t('新传输', 'New transfer') : t('返回重试', 'Try again'),
        () => run('reset', { id }), true);
    }
    updateProgress();
  }

  function updateProgress() {
    if (countdown) updateClock();
    if (snapshot.phase === 'waiting') return;
    let bytes = 0, all = 0;
    snapshot.files.forEach((file, i) => {
      const elements = progressRows[i];
      if (!elements) return;
      bytes += file.done;
      all += file.size;
      const { state, row, name } = elements;
      if (file.savedName && file.savedName !== file.name) {
        name.textContent = file.savedName;
        name.title = file.name + ' → ' + file.savedName;
      }
      let label = '';
      if (file.saved) label = t('已保存', 'Saved');
      else if (snapshot.phase === 'transferring' && file.done > 0) {
        label = file.done >= file.size ? t('校验中', 'Verifying') : Math.floor(100 * file.done / file.size) + '%';
      } else if (isFinished(snapshot)) label = t('未确认保存', 'Unconfirmed');
      if (state.textContent !== label) state.textContent = label;
      row.classList.toggle('saved', file.saved);
    });
    if (progressBar) {
      progressBar.value = all ? bytes / all : Number(snapshot.files.every(file => file.saved));
      counter.textContent = q.formatSize(bytes) + ' / ' + q.formatSize(all) + ' · ' + Math.floor(progressBar.value * 100) + '%';
    }
  }

  function render() {
    const phone = phoneRoute('send').provider !== 'off' || phoneRoute('receive').provider !== 'off';
    // A disabled phone tab must not initiate discovery or start a listener.
    if (!phone && mode === 'phone') mode = 'receive';
    setup.hidden = phone || snapshot.phase !== 'idle';
    setupLabel.textContent = t('设置手机互传', 'Set up phone transfers');
    title.textContent = t('局域网互传', 'LAN transfer');
    host.textContent = snapshot.name || '';
    host.title = host.textContent;
    close.title = t('关闭面板', 'Close panel');
    close.setAttribute('aria-label', close.title);
    dialog.dataset.phase = snapshot.phase;
    dialog.dataset.mode = mode;
    feedback('');
    tabs.replaceChildren();
    controls.replaceChildren();
    body.replaceChildren();
    body.scrollTop = 0;
    progressRows = [];
    progressBar = counter = countdown = null;
    tabs.hidden = snapshot.phase !== 'idle';
    if (snapshot.phase === 'waiting') return waiting();
    if (snapshot.phase !== 'idle') return transfer();
    for (const [tab, label, glyph] of [
      ['send', t('发送到电脑', 'Send to PC'), 'lan-send'],
      ['receive', t('电脑接收', 'Receive on PC'), 'lan-receive'],
      ['phone', t('手机互传', 'Phone'), 'lan-phone'],
    ]) {
      if (tab === 'phone' && !phone) continue;
      const control = button('', label, () => {
        if (mode === tab || busy) return;
        mode = tab;
        code = '';
        render();
        tabs.querySelector('[data-lan-mode="' + mode + '"]').focus();
      }, glyph);
      control.dataset.lanMode = tab;
      control.setAttribute('aria-pressed', String(mode === tab));
      tabs.append(control);
    }
    if (mode === 'phone') phoneForm();
    else if (mode === 'receive') receiveForm();
    else sendForm();
  }

  // Phone settings can be opened on top of this dialog.
  window.FileSkiffI18n.onChange(() => {
    if (dialog.open && snapshot.phase === 'idle' && !busy) render();
  });

  function markTransfer() {
    const entry = document.querySelector('.operation-bar [data-action="lan"]');
    if (!entry) return;
    entry.classList.toggle('lan-active', active(snapshot));
    entry.classList.toggle('lan-pending', snapshot.phase === 'confirm');
  }

  // A response from an older poll must not undo an accept, cancellation or reset.
  async function run(action, args = {}) {
    if (busy) return;
    clearTimeout(pollTimer);
    const serial = ++epoch;
    if (action !== 'status') lock(true);
    try {
      const next = await rpc(action, args);
      if (serial !== epoch) return;
      if (action === 'reset') {
        nearby = null;
        if (snapshot.phase === 'done') address = '';
      }
      const changed = next.phase !== snapshot.phase || next.id !== snapshot.id ||
        next.code !== snapshot.code || next.peer !== snapshot.peer || next.files.length !== snapshot.files.length || next.message !== snapshot.message;
      snapshot = next;
      markTransfer();
      if (next.role) mode = next.role;
      if (next.folder && !folder) folder = next.folder;
      if (next.phase !== 'idle') code = '';
      if (dialog.open) {
        if (changed || action !== 'status') render();
        else if (active(snapshot)) updateProgress();
      } else if (changed && next.phase === 'confirm') {
        alertPending = true;
      } else if (changed && isFinished(next)) {
        alertPending = false;
        q.toast(next.message || (next.phase === 'done' ? t('文件传输完成', 'Transfer complete') : t('文件传输已结束', 'Transfer ended')), next.phase === 'error');
      }
      if (changed && next.role === 'receive' && isFinished(next)) q.refresh(true);
      if (alertPending && next.phase === 'confirm' && !document.querySelector('dialog:modal') && document.hasFocus()) {
        alertPending = false;
        render();
        dialog.showModal();
        close.focus();
      }
    } catch (error) {
      if (serial !== epoch) return;
      feedback(error.message, true);
    } finally {
      if (serial === epoch) {
        if (action !== 'status') lock(false);
        if (active(snapshot)) pollTimer = setTimeout(() => run('status'), 360);
      }
    }
  }

  async function show(items = [], initial = 'send', { shelf } = {}) {
    if (dialog.open) return;
    if (busy) {
      dialog.showModal();
      return;
    }
    if (shelf !== undefined && (!Number.isSafeInteger(shelf?.revision) ||
      !Array.isArray(shelf.ids) || shelf.ids.length !== items.length ||
      !shelf.ids.every(Number.isSafeInteger))) {
      q.toast(t('暂存清单已变化，请重新选择。', 'The shelf changed. Select the files again.'), true);
      return;
    }
    shelfRevision = shelf?.revision ?? null;
    selection = shelf ? items.map((item, i) => ({ ...item, shelfId: shelf.ids[i] })) : items.slice();
    code = '';
    address = '';
    nearby = null;
    mode = initial;
    alertPending = false;
    clearTimeout(pollTimer);
    ++epoch;
    lock(true);
    title.textContent = t('局域网互传', 'LAN transfer');
    feedback(t('正在读取传输状态…', 'Loading transfer status…'));
    setup.hidden = true;
    tabs.hidden = true;
    controls.replaceChildren();
    body.replaceChildren();
    dialog.showModal();
    try {
      snapshot = await rpc('status');
      if (isFinished(snapshot) && dismissed === snapshot.id) {
        snapshot = await rpc('reset', { id: snapshot.id });
      }
      markTransfer();
      if (snapshot.role) mode = snapshot.role;
      if (!folder) folder = snapshot.folder || q.activePane()?.path || '';
      if (dialog.open) render();
      if (active(snapshot)) pollTimer = setTimeout(() => run('status'), 360);
    } catch (error) {
      if (dialog.open) {
        feedback(error.message, true);
        action('lanRetry', t('重试', 'Retry'), () => { dialog.close(); show(selection, initial, outgoing()); }, true);
      }
    } finally { lock(false); }
  }

  dialog.addEventListener('close', () => {
    if (!dialog.open) {
      if (isFinished(snapshot)) dismissed = snapshot.id;
      nearby = null;
      code = '';
    }
  });
  window.FileSkiffLan = { show, mountPhone, canSendToPhone };
})();
