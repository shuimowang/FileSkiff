(() => {
  'use strict';
  const q = window.Qingyu;
  const { t } = window.FileSkiffI18n;
  const rpc = (action, args = {}) => q.rpc('lan', { action, ...args });
  const active = state => ['waiting', 'connecting', 'confirm', 'awaiting', 'transferring'].includes(state.phase);
  const isFinished = state => ['done', 'error', 'cancelled'].includes(state.phase);
  const count = n => t(n + ' 个文件', n + (n === 1 ? ' file' : ' files'));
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
  header.append(icon('lan'), title, host, close);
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
  let busy = false, epoch = 0, pollTimer, nearby;
  let progressRows = [], progressBar, counter, countdown;
  let alertPending = false, dismissed = 0;

  function feedback(text, error = false) {
    status.classList.toggle('error', error);
    status.textContent = text || '';
  }
  function lock(locked) {
    busy = locked;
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

  function fileProblem(file) {
    if (file.isDir) return t('请先压缩文件夹', 'Compress the folder first');
    if (mode === 'phone') {
      if (file.size > 256 * 1024 * 1024) return t('超过 256 MiB', 'Over 256 MiB');
      if (file.name.length > 120) return t('文件名过长', 'Name too long');
    }
    return '';
  }

  function fileList(files, draft = false) {
    const section = node('section', 'lan-files');
    const summary = node('div', 'lan-summary');
    const total = files.reduce((sum, file) => sum + (file.size || 0), 0);
    summary.append(node('strong', '', count(files.length)), node('span', '', q.formatSize(total)));
    const list = node('ul', 'lan-file-list');
    list.tabIndex = 0;
    list.setAttribute('aria-label', t('文件清单', 'Files'));
    progressRows = [];
    for (const file of files) {
      const row = node('li', 'lan-file');
      const name = node('span', 'lan-filename', file.name);
      name.title = file.path || file.name;
      const size = node('span', 'lan-bytes', file.isDir ? '' : q.formatSize(file.size));
      const state = node('span', 'lan-file-state', draft ? fileProblem(file) : '');
      row.append(icon(file.isDir ? 'folder' : 'lan-file'), name, size, state);
      if (draft) {
        if (state.textContent) row.classList.add('invalid');
        const remove = iconButton('', 'close', t('移除 ', 'Remove ') + file.name, () => {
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

  function draftList() {
    if (!selection.length) {
      body.append(node('p', 'lan-hint', t('请在文件列表中选中要发送的文件，再打开「局域网互传」。',
        'Select files in the file list, then reopen LAN transfer.')));
      return false;
    }
    const limit = mode === 'phone' ? 32 : 128;
    if (selection.length > limit) {
      feedback(t('一次最多发送 ' + limit + ' 个文件，请分批选择。', 'Select up to ' + limit + ' files at a time.'), true);
      return false;
    }
    fileList(selection, true);
    if (selection.some(fileProblem)) {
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
      if (!send.disabled && !busy) run('send', { paths: selection.map(f => f.path), address, code });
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

  function phoneForm() {
    const intro = node('div', 'lan-phone');
    const text = node('div');
    text.append(node('strong', '', 'Quicker Link'), node('p', 'lan-hint', t(
      '同一局域网内扫码配对，在 Quicker Link 中确认发送。所有已连接的手机都可接收，请先核对设备。',
      'Pair on the same LAN. Check the connected devices before sending in Quicker Link. Every connected phone can accept the offer.')),
      node('p', 'lan-hint', t(
        '手机传回电脑时，在 Android 分享菜单选择 Quicker Link。保存位置见配对页。',
        'To send to your PC, select Quicker Link in the Android share menu. The pairing screen shows the save location.')));
    intro.append(icon('lan-phone'), text);
    body.append(intro);
    const ready = selection.length > 0 && draftList();
    if (!status.textContent) feedback(t('需安装 Quicker 和 Quicker Link 动作。每批最多 32 个，单个上限 256 MiB。',
      'Requires Quicker and Quicker Link. Up to 32 files, 256 MiB each.'));
    action('lanPhoneHelp', t('安装动作', 'Get action'), () => handoff('phone_help'), false, 'external');
    action('lanPair', t('打开配对', 'Pair phone'), () => handoff('phone', []), !selection.length);
    if (selection.length) {
      const hand = action('lanPhone', t('加入发送队列', 'Queue files'),
        () => handoff('phone', selection.map(item => item.path)), true, 'lan-send');
      hand.disabled = !ready;
    }
  }
  async function handoff(action, paths) {
    if (busy) return;
    lock(true);
    try {
      const reply = await rpc(action, { paths });
      if (action === 'phone') {
        if (!reply?.ok) throw new Error(t('无法打开 Quicker Link。', 'Could not open Quicker Link.'));
        dialog.close();
        if (!paths.length) q.toast(t('已打开 Quicker Link 配对页。', 'Opened Quicker Link pairing.'));
        else if (reply.count) q.toast(t(
          '已加入 ' + count(reply.count) + '，请在 Quicker Link 中确认发送。',
          'Added ' + count(reply.count) + '. Confirm the transfer in Quicker Link.'));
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
      feedback(message || t('已保存 ' + count(received), count(received) + ' saved'), phase === 'error');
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

  async function show(items = [], initial = 'send') {
    if (dialog.open) return;
    if (busy) {
      dialog.showModal();
      return;
    }
    selection = items.slice();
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
        action('lanRetry', t('重试', 'Retry'), () => { dialog.close(); show(selection, initial); }, true);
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
  window.FileSkiffLan = { show };
})();
