/* Caveman 用量助手 — 前端逻辑（纯原生 JS，Tauri withGlobalTauri） */
(function () {
  'use strict';

  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;

  const $ = (sel) => document.querySelector(sel);

  const PAGE_META = {
    overview: ['概览', '服务状态、Codex 接入与核心用量一览。'],
    reports: ['用量报告', '官方生成的用量统计与消耗分析报告，独立隔离展示。'],
    modules: ['模块设置', '六个压缩模块的真实开关、遥测与诊断入口。'],
  };

  const state = {
    snap: null,
    page: 'overview',
    busy: null, // null | 'start' | 'stop' | 'quit' | 'module' | 'telemetry'
    pendingModule: null,
    opMessage: null, // { kind: 'ok' | 'err' | 'warn', text }
    showInstallHelp: false,

    reportKind: 'stats',
    statsDays: 30,
    statsAllTime: false,
    reportHtml: { stats: undefined, learn: undefined },
    reportMeta: { stats: null, learn: null },
    reportCover: { stats: null, learn: null },
    reportLoadedTs: { stats: null, learn: null },
    reportBusy: false,
    reportLoading: false,
    reportError: null,

    diagPreview: null,
    toastTimer: null,
  };

  // ───────────── helpers ─────────────

  const esc = (s) =>
    String(s == null ? '' : s).replace(/[&<>"']/g, (c) => ({
      '&': '&amp;',
      '<': '&lt;',
      '>': '&gt;',
      '"': '&quot;',
      "'": '&#39;',
    }[c]));

  const num = (n) => (typeof n === 'number' && isFinite(n) ? n.toLocaleString('en-US') : '—');
  const fmtUsd = (v) => {
    if (typeof v !== 'number' || !isFinite(v)) return '—';
    return '$' + (Math.abs(v) < 1 ? v.toFixed(4) : v.toFixed(2));
  };
  const fmtBytes = (n) => {
    if (!n && n !== 0) return '—';
    if (n < 1024) return n + ' B';
    if (n < 1024 * 1024) return (n / 1024).toFixed(1) + ' KB';
    return (n / 1024 / 1024).toFixed(2) + ' MB';
  };
  const localTime = (ts) => {
    if (!ts) return '—';
    const d = new Date(ts);
    if (isNaN(d.getTime())) return String(ts);
    const p = (n) => String(n).padStart(2, '0');
    return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
  };
  const localShort = (ts) => {
    if (!ts) return '—';
    const d = new Date(ts);
    if (isNaN(d.getTime())) return String(ts);
    const p = (n) => String(n).padStart(2, '0');
    return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
  };
  const isBusy = () => state.busy !== null;

  function effectiveState() {
    if (state.busy === 'start') return 'starting';
    if (state.busy === 'stop' || (state.busy === 'quit' && state.quitStops)) return 'stopping';
    if (!state.snap) return 'checking';
    return state.snap.service.state;
  }

  function statusInfo() {
    const s = effectiveState();
    switch (s) {
      case 'checking':
        return { key: s, label: '检测中', pill: 'busy', dot: 'busy', side: '正在检测…' };
      case 'starting':
        return { key: s, label: '启动中', pill: 'busy', dot: 'busy', side: '正在启动服务…' };
      case 'stopping':
        return { key: s, label: '停止中', pill: 'busy', dot: 'busy', side: '正在停止服务…' };
      case 'running':
        return { key: s, label: '运行中', pill: 'ok', dot: 'ok', side: '运行中 · 127.0.0.1:8787' };
      case 'error':
        return { key: s, label: '服务异常', pill: 'err', dot: 'err', side: '服务异常' };
      case 'not_installed':
        return { key: s, label: '未安装', pill: 'warn', dot: 'warn', side: '未安装 Caveman CLI' };
      default:
        return { key: 'stopped', label: '已停止', pill: '', dot: '', side: '已停止' };
    }
  }

  function toast(text, isErr) {
    const el = $('#toast');
    el.textContent = text;
    el.className = 'toast' + (isErr ? ' err' : '');
    clearTimeout(state.toastTimer);
    state.toastTimer = setTimeout(() => {
      el.className = 'toast hidden';
    }, isErr ? 4200 : 2400);
  }

  // ───────────── data flow ─────────────

  let lastRefreshAt = 0;

  async function doRefresh(loud, force) {
    if (isBusy()) return;
    const now = Date.now();
    // 自动轮询 / 窗口聚焦可能连续触发：短时间内只放行一次，手动刷新(force)除外
    if (!force && now - lastRefreshAt < 4000) return;
    lastRefreshAt = now;
    try {
      const snap = await invoke('get_state', { force: !!force });
      applySnap(snap, loud !== false);
    } catch (e) {
      if (loud) toast('状态检测失败：' + String(e), true);
    }
  }

  let lastSnapSig = '';

  function snapSignature(snap) {
    try {
      const c = JSON.parse(JSON.stringify(snap));
      c.checked_at = '';
      c.checked_ts = 0;
      if (c.service) c.service.last_check = '';
      return JSON.stringify(c);
    } catch (e) {
      return '';
    }
  }

  function applySnap(snap, allowReportReload) {
    state.snap = snap;
    if (state.page === 'reports' && allowReportReload) {
      const kind = state.reportKind;
      const meta = snap.reports ? snap.reports[kind] : null;
      if (meta && meta.exists && state.reportLoadedTs[kind] !== meta.mtime_ts) {
        // 报告文件在磁盘上更新了：重新载入（不改变用户当前筛选控件）
        state.reportLoadedTs[kind] = meta.mtime_ts;
        loadReport(kind, true);
      }
    }
    const sig = snapSignature(snap);
    if (sig !== lastSnapSig) {
      lastSnapSig = sig;
      render();
    } else {
      // 数据没有实质变化：不重建 DOM（避免定时刷新造成闪烁 / iframe 重载 / 焦点丢失）
      renderSide();
    }
  }

  // ───────────── render: chrome ─────────────

  function renderTop() {
    const snap = state.snap;
    const [title, sub] = PAGE_META[state.page];
    $('#page-title').textContent = title;
    $('#page-subtitle').textContent = sub;

    const badge = $('#version-badge');
    if (snap && snap.installed) {
      badge.textContent =
        'CLI ' + (snap.cli.version ? 'v' + snap.cli.version : '已安装') +
        (snap.cli.binary_release ? ' · ' + snap.cli.binary_release : '');
    } else if (snap) {
      badge.textContent = 'CLI 未安装';
    } else {
      badge.textContent = 'CLI 检测中…';
    }

    const si = statusInfo();
    const pill = $('#status-pill');
    pill.className = 'pill ' + si.pill;
    pill.innerHTML = '<i class="dot"></i><span>' + esc(si.label) + '</span>';
  }

  function renderSide() {
    const si = statusInfo();
    $('#side-status').textContent = si.side;
    $('#side-dot').className = 'side-dot ' + si.dot;
    const t = state.snap && state.snap.checked_at ? '上次检测 ' + state.snap.checked_at.slice(5) : '尚未检测';
    $('#side-time').textContent = t;
    const btn = $('#btn-refresh-side');
    btn.disabled = isBusy();
    btn.textContent = '重新检测';
  }

  function renderFoot() {
    const snap = state.snap;
    const foot = $('#main-foot');
    if (snap && snap.installed) {
      foot.innerHTML =
        '数据来源：<code>caveman status --json</code> · <code>caveman stats --json</code> · <code>caveman doctor codex</code> · <code>caveman telemetry status</code>' +
        '<br>本应用只读取本机 CLI 输出与官方报告，不修改 Caveman 数据库或会话原文';
    } else {
      foot.textContent = 'Caveman for Windows · 本地用量管理助手 · 所有控制均需你手动触发';
    }
  }

  function render() {
    renderTop();
    renderSide();
    document.querySelectorAll('.nav-item').forEach((el) => {
      el.classList.toggle('active', el.dataset.page === state.page);
    });
    $('#page-overview').classList.toggle('hidden', state.page !== 'overview');
    $('#page-reports').classList.toggle('hidden', state.page !== 'reports');
    $('#page-modules').classList.toggle('hidden', state.page !== 'modules');
    if (state.page === 'overview') renderOverview();
    if (state.page === 'reports') renderReports();
    if (state.page === 'modules') renderModules();
    renderFoot();
  }

  // ───────────── render: overview ─────────────

  function primaryButtonHtml(snap) {
    const svc = snap.service;
    if (state.busy === 'start') {
      return '<button class="btn primary lg" disabled><span class="spin"></span>正在启动…</button>';
    }
    if (state.busy === 'stop' || state.busy === 'quit') {
      return '<button class="btn primary lg" disabled><span class="spin"></span>正在停止…</button>';
    }
    if (state.busy) {
      return '<button class="btn primary lg" disabled>处理中…</button>';
    }
    if (svc.state === 'not_installed') {
      return '<button class="btn primary lg" data-action="install-help">查看安装说明</button>';
    }
    if (svc.state === 'running') {
      return '<button class="btn dark lg" data-action="ask-stop">停止服务</button>';
    }
    if (svc.state === 'error') {
      if (svc.port_conflict) {
        return '<button class="btn primary lg" disabled>无法启动（端口被占用）</button>';
      }
      return '<button class="btn primary lg" data-action="start">重新启动</button>';
    }
    return '<button class="btn primary lg" data-action="start">启动服务</button>';
  }

  function renderHero(snap) {
    const svc = snap.service;
    const si = statusInfo();
    const dotCls =
      svc.state === 'running' ? 'ok' : svc.state === 'error' ? 'err' : state.busy === 'start' || state.busy === 'stop' ? 'busy' : '';

    let sub = '';
    if (svc.state === 'running') {
      sub = `http://${esc(svc.host)}:${esc(svc.port)} · 进程 ${esc(svc.process_name || 'caveman-proxy.exe')} · PID ${svc.pid != null ? esc(svc.pid) : '—'} · 模式 ${esc(svc.mode || '—')}`;
    } else if (svc.state === 'error') {
      sub = svc.port_conflict
        ? `${esc(svc.host)}:${esc(svc.port)} · 端口被非 Caveman 进程占用`
        : `${esc(svc.host)}:${esc(svc.port)} · 需要处理（见下方说明）`;
    } else if (svc.state === 'not_installed') {
      sub = '未检测到 Caveman CLI 与运行时';
    } else {
      sub = `${esc(svc.host)}:${esc(svc.port)} 当前无监听 · 本地代理尚未启动`;
    }

    const metaBits = [`最近检测 ${esc(snap.checked_at || '—')}`];
    if (svc.state === 'running') {
      metaBits.push(svc.managed_by_app ? '由本应用启动（本次会话）' : '外部启动 · 已识别复用');
      if (svc.started_at) metaBits.push('启动于 ' + esc(svc.started_at));
    } else if (svc.state === 'stopped') {
      metaBits.push('打开窗口只检测状态，不自动启动');
    }

    let msgHtml = '';
    const hasErrMsg = state.opMessage && state.opMessage.kind === 'err';
    if (state.opMessage && (hasErrMsg || svc.state !== 'error')) {
      msgHtml = `<div class="hero-msg ${state.opMessage.kind}">${esc(state.opMessage.text)}</div>`;
    } else if (svc.state === 'error' && svc.error) {
      msgHtml = `<div class="hero-msg err"><b>${esc(si.label)}</b>：${esc(svc.error)}${svc.detail ? '<br>' + esc(svc.detail) : ''}</div>`;
    } else if (svc.detail) {
      msgHtml = `<div class="hero-msg warn">${esc(svc.detail)}</div>`;
    } else if (state.opMessage) {
      msgHtml = `<div class="hero-msg ${state.opMessage.kind}">${esc(state.opMessage.text)}</div>`;
    }

    const kv = [
      ['监听地址', svc.listen || `${svc.host}:${svc.port}`],
      ['端口', String(svc.port)],
      ['进程', svc.state === 'running' || svc.pid != null ? `${svc.process_name || '—'} · PID ${svc.pid != null ? svc.pid : '—'}` : '—'],
      ['运行模式', svc.mode || '—'],
      ['归属', svc.owner || '—'],
      ['健康检查', svc.health_ok ? `通过（${svc.health && svc.health.service ? svc.health.service : 'caveman-proxy'} · ok）` : '未通过'],
      ['运行记录', svc.stale_run_file ? '残留下旧记录（进程不存在，已忽略）' : svc.state === 'running' ? '有效' : '无'],
      ['启动来源', svc.state === 'running' ? (svc.managed_by_app ? '本应用（本次会话）' : '外部（已识别并复用）') : '—'],
      ['CLI 解释器', snap.cli.node || '—'],
      ['CLI 入口', snap.cli.script || '—'],
    ];
    const detailsHtml = `<details class="hero-details"><summary>服务详情（端点、进程与健康）</summary><div class="kv-grid">${kv
      .map(([k, v]) => `<div class="kv"><span class="k">${esc(k)}</span><span class="v">${esc(v)}</span></div>`)
      .join('')}</div></details>`;

    return `<div class="card hero">
      <div class="hero-main">
        <div>
          <div class="eyebrow">Caveman 本地服务</div>
          <div class="hero-state"><i class="dot-lg ${dotCls}"></i><span>${esc(si.label)}</span></div>
          <div class="hero-sub">${sub}</div>
          <div class="hero-meta">${metaBits.map((x) => `<span>${x}</span>`).join('')}</div>
        </div>
        <div class="hero-actions">
          ${primaryButtonHtml(snap)}
          <button class="btn ghost" data-action="refresh" ${isBusy() ? 'disabled' : ''}>重新检测</button>
        </div>
      </div>
      ${msgHtml}
      ${detailsHtml}
    </div>`;
  }

  function renderInstallHelp(snap) {
    const nodeLine = snap.cli.node
      ? `已检测到 Node.js：<code>${esc(snap.cli.node)}</code>`
      : '未检测到 node.exe。请先安装 Node.js ≥ 22.13（LTS）。';
    return `<div class="card">
      <div class="card-head-row"><div><h2>安装 Caveman CLI（由你手动执行）</h2><p class="card-sub">本应用不会自动安装软件、修改系统或添加开机自启。请在终端中自行确认执行。</p></div>
      ${snap.service.state !== 'not_installed' ? '<button class="btn sm ghost" data-action="install-help">收起</button>' : ''}</div>
      <div class="section-mini">
        <div class="mini-row"><span class="mini-ico">1</span><div><b>准备 Node.js ≥ 22.13</b><div>${nodeLine}</div></div></div>
        <div class="mini-row"><span class="mini-ico">2</span><div><b>全局安装官方 CLI</b><pre class="cmd">npm.cmd install -g @caveman-ai/cli@latest</pre></div></div>
        <div class="mini-row"><span class="mini-ico">3</span><div><b>下载签名运行时组件（一次性）</b><pre class="cmd">caveman setup --install</pre></div></div>
        <div class="mini-row"><span class="mini-ico">✓</span><div>完成后点击「重新检测」。应用检测到 CLI 与运行时完整后，启动/停止与报告按钮即可使用。</div></div>
      </div>
    </div>`;
  }

  function renderIntegrationCard(snap) {
    const cx = snap.codex || {};
    const svc = snap.service;
    const wired = !!cx.wired;

    const wiredChip = wired
      ? '<span class="chip ok">已配置（native）</span>'
      : '<span class="chip">未配置</span>';
    let verChip = '';
    if (cx.version_status === 'older') {
      verChip = `<span class="chip warn">低于 Caveman 测试版本 ${esc(cx.tested_version || '—')}</span>`;
    } else if (cx.version_status === 'unreported') {
      verChip = '<span class="chip">版本未上报</span>';
    }

    const running = svc.state === 'running';
    let flowLine = '';
    let evidenceChip = '<span class="chip">尚无流量证据</span>';
    if (cx.request_count > 0) {
      evidenceChip = cx.successful_count > 0
        ? '<span class="chip ok">流量已验证</span>'
        : '<span class="chip warn">有请求记录 · 尚未成功完成</span>';
      flowLine = `近 30 天代理记录到 <b>${num(cx.request_count)}</b> 次 Codex 请求（成功 ${num(cx.successful_count)} · 未完成 ${num(cx.failed_count)}）`;
      if (cx.last_request_at) flowLine += `；最近一次 ${esc(localTime(cx.last_request_at))}`;
    } else {
      flowLine = '近 30 天未捕获到经过代理的 Codex 请求。接入配置存在 ≠ 流量已走通，只有请求出现在代理记录里才算流量证据成立。';
    }

    let flowNote = '';
    if (wired && !running) {
      flowNote = '<div class="note" style="color:var(--amber)">Codex 已配置指向 127.0.0.1:8787，但代理当前未运行：此时 Codex 的模型请求会失败。请点击「启动服务」，或先停止服务以恢复直连。不过：停止服务时本应用会自动解除接入。</div>';
    } else if (!wired && running) {
      flowNote = '<div class="note" style="color:var(--amber)">代理正在运行，但 Codex 尚未接入。<button class="inline-link" data-action="start">立即接入 Codex</button></div>';
    } else if (!wired && !running) {
      flowNote = '<div class="note">当前 Codex 保持直连配置（不使用代理）。点击「启动服务」会通过官方命令自动重新接入。</div>';
    }

    const warnItems = (snap.notes || []).map((n) => `<li>${esc(n)}</li>`).join('');

    return `<div class="card">
      <div class="card-head-row">
        <div><h2>Codex 接入</h2><p class="card-sub">接入配置、运行状态与流量证据三者分开呈现。</p></div>
      </div>
      <div class="integ-row">
        <div class="integ-k">配置接入</div>
        <div class="integ-v">
          <div class="line">${wiredChip}<span class="chip mono">${esc(cx.version || '未检测到 codex-cli')}</span>${verChip}</div>
          <div class="note">配置位置 <code>~/.codex/config.toml</code>（官方 <code>caveman:native</code> 标记管理）${cx.pack_version ? ' · 集成包 v' + esc(cx.pack_version) : ''}</div>
        </div>
      </div>
      <div class="integ-row">
        <div class="integ-k">运行状态</div>
        <div class="integ-v">
          <div class="line">
            <span class="chip ${svc.health_ok ? 'ok' : 'warn'}">代理健康 ${svc.health_ok ? '正常' : svc.port_conflict ? '端口冲突' : '未运行'}</span>
            <span class="chip ${cx.routing ? 'ok' : ''}">路由 ${cx.routing ? '已生效' : '未生效'}</span>
            <span class="chip ${cx.lifecycle_hooks ? 'ok' : ''}">hooks ${cx.lifecycle_hooks ? '已信任' : '未信任'}</span>
            <span class="chip ${cx.mcp_recovery ? 'ok' : ''}">MCP 恢复 ${cx.mcp_recovery ? '可用' : '不可用'}</span>
          </div>
          <div class="note">hooks 未信任时 Caveman 的生命周期钩子不会运行；本应用不会代为在 Codex 中授权，也不会依赖 hooks 启停代理。</div>
        </div>
      </div>
      <div class="integ-row">
        <div class="integ-k">流量证据</div>
        <div class="integ-v">
          <div class="line">${evidenceChip}${flowLine}${flowNote}</div>
          <div class="note">Codex 桌面端与 CLI 共用 <code>~/.codex/config.toml</code>；官方统计中的 <code>agent=codex</code> 无法区分客户端来源，需结合实际发起请求的时间核对。本卡片只在出现真实请求记录后展示「流量已验证」。</div>
        </div>
      </div>
      ${warnItems ? `<ul class="warn-list">${warnItems}</ul>` : ''}
    </div>`;
  }

  function dataQualityNote(u, cx) {
    if (u.requests === 0) {
      return { cls: 'empty', text: '暂无代理流量记录。启动服务并通过 Codex（桌面或 CLI）发起请求后，记录会出现在这里。' };
    }
    if (u.successful === 0) {
      return {
        cls: 'warn',
        text: `已记录 ${num(u.requests)} 次请求，但均未完成（0 次成功）：当前没有可用的 Token 计量。可能原因是请求到达代理后上游未完成或被中断，统计以实际记录为准。`,
      };
    }
    if (u.measured === 0) {
      return { cls: 'warn', text: `${num(u.successful)} 次请求已完成，但尚未产生 Token 计量（measured = 0）；暂不显示节省量。` };
    }
    return { cls: 'ok', text: `已计量 ${num(u.measured)} 次请求，Token 统计可用。` };
  }

  function renderUsageCard(snap) {
    const u = snap.usage || {};
    const head = `<div class="card-head-row">
      <div><h2>用量概览</h2><p class="card-sub">来自官方 <code>caveman stats --json</code>，仅覆盖经过本地代理的请求。</p></div>
      <span class="chip">${u.window_days ? '近 ' + esc(u.window_days) + ' 天' : '统计周期'} · UTC</span>
    </div>`;

    if (snap.usage_error && !u.loaded) {
      return `<div class="card">${head}<div class="usage-note err">读取失败：${esc(snap.usage_error)}</div>
        <div class="row-actions"><button class="btn sm" data-action="refresh">重新检测</button></div></div>`;
    }
    if (!u.loaded) {
      return `<div class="card">${head}<div class="usage-note empty">正在读取用量…</div></div>`;
    }

    const hasToken = u.measured > 0 && (u.input_tokens + u.output_tokens > 0 || u.before_tokens + u.after_tokens > 0);
    const tokensValue = hasToken ? num(u.input_tokens + u.output_tokens) : '—';
    const savedValue = u.saved_tokens > 0 ? num(u.saved_tokens) : '—';
    const apiValue = typeof u.api_equivalent_spend_usd === 'number' ? fmtUsd(u.api_equivalent_spend_usd) : typeof u.api_spend_usd === 'number' ? fmtUsd(u.api_spend_usd) : '—';

    const quality = dataQualityNote(u);
    const providersLine = (u.providers || [])
      .map((p) => `${esc(p.provider)} × ${num(p.requests)}（未完成 ${num(p.failed)}）`)
      .join('、');

    const footBits = [
      `<span>统计窗口 <b>${esc(localShort(u.window_from))} → ${esc(localShort(u.window_to))}</b>（UTC 时间）</span>`,
      `<span>报告生成 <b>${esc(localTime(u.generated_at))}</b></span>`,
      `<span>口径 <b>${esc(u.basis || '—')}</b>${u.token_basis ? ' · ' + esc(u.token_basis) : ''}</span>`,
      providersLine ? `<span>来源 <b>${providersLine}</b></span>` : '',
      `<span>最近请求 <b>${u.last_request_at ? esc(localTime(u.last_request_at)) : '—'}</b></span>`,
    ].filter(Boolean);

    return `<div class="card">
      ${head}
      <div class="stat-grid">
        <div class="stat"><div class="label">请求数</div><div class="value">${num(u.requests)}</div><div class="sub">成功 ${num(u.successful)} · 未完成 ${num(u.failed)}</div></div>
        <div class="stat"><div class="label">Token（输入 + 输出）</div><div class="value ${hasToken ? '' : 'muted'}">${tokensValue}</div><div class="sub">${hasToken ? `输入 ${num(u.input_tokens)} · 输出 ${num(u.output_tokens)}` : `无可用计量 · 未计量 ${num(u.unmeasured)}`}</div></div>
        <div class="stat"><div class="label">节省 Token（估算）</div><div class="value ${u.saved_tokens > 0 ? '' : 'muted'}">${savedValue}</div><div class="sub">${u.saved_tokens > 0 ? `口径 ${esc(u.basis || 'inferred')} · 非账单` : '暂无对比基线'}</div></div>
        <div class="stat"><div class="label">API 等价费用（估算）</div><div class="value ${apiValue === '—' ? 'muted' : ''}">${apiValue}</div><div class="sub">已计价 ${num(u.priced_requests)} · 未计价 ${num(u.unpriced_requests)}</div></div>
      </div>
      <div class="usage-note ${quality.cls}">${esc(quality.text)}</div>
      <div class="usage-foot">${footBits.join('')}</div>
      <div class="usage-foot" style="border-top:0;margin-top:4px;padding-top:0">
        <span>API 实际估算 <b>${fmtUsd(u.api_spend_usd)}</b></span>
        <span>API 节省（估算）<b>${fmtUsd(u.api_savings_usd)}</b></span>
        <span>订阅等价（API 价）<b>${fmtUsd(u.api_equivalent_spend_usd)}</b></span>
        <span>订阅等价节省 <b>${fmtUsd(u.api_equivalent_savings_usd)}</b></span>
        <span>缓存读取 <b>${hasToken ? num(u.cache_read_tokens) : '—'}</b> · 写入 <b>${hasToken ? num(u.cache_write_tokens) : '—'}</b></span>
      </div>
      <p class="card-sub" style="margin-top:10px">API 等价费用是按公开价目推算的估算值（${esc(u.basis || 'inferred')}），不代表 ChatGPT / Caveman 订阅的实际账单；订阅用量与 API 费用分开呈现。${u.caveats_count ? ' 官方统计附注 ' + u.caveats_count + ' 条，详见用量报告。' : ''}</p>
    </div>`;
  }

  function renderOverview() {
    const el = $('#page-overview');
    const snap = state.snap;
    if (!snap) {
      el.innerHTML = `<div class="card"><div class="empty-big"><div class="big-ico"><span class="spin" style="width:20px;height:20px;border:2px solid currentColor;border-right-color:transparent;border-radius:50%;display:inline-block;animation:spin .8s linear infinite"></span></div><h3>正在检测本机 Caveman 状态</h3><p>只读取 CLI 状态与端口健康，不会启动或修改任何服务。</p></div></div>`;
      return;
    }
    const parts = [renderHero(snap)];
    if (snap.service.state === 'not_installed') {
      parts.push(renderInstallHelp(snap));
      el.innerHTML = parts.join('');
      return;
    }
    if (state.showInstallHelp) parts.push(renderInstallHelp(snap));
    parts.push(`<div class="grid-2">${renderIntegrationCard(snap)}${renderUsageCard(snap)}</div>`);
    el.innerHTML = parts.join('');
  }

  // ───────────── render: reports ─────────────

  function reportBusyAttr() {
    return state.reportBusy ? 'disabled' : '';
  }

  function renderReports() {
    const kind = state.reportKind;
    const snap = state.snap;

    $('#report-tabs').innerHTML = [
      ['stats', '用量统计'],
      ['learn', '消耗分析'],
    ]
      .map(
        ([k, label]) =>
          `<button role="tab" data-action="report-tab" data-kind="${k}" class="${k === kind ? 'active' : ''}" aria-selected="${k === kind}">${label}</button>`
      )
      .join('');

    const meta = state.reportMeta[kind] || (snap && snap.reports ? snap.reports[kind] : null);
    const busy = state.reportBusy;
    let controls = '';
    if (kind === 'stats') {
      const days = state.statsDays;
      controls = `<div class="seg" role="group" aria-label="统计周期">
          <button data-action="stats-filter" data-mode="7" class="${!state.statsAllTime && days === 7 ? 'active' : ''}" ${reportBusyAttr()}>近 7 天</button>
          <button data-action="stats-filter" data-mode="30" class="${!state.statsAllTime && days === 30 ? 'active' : ''}" ${reportBusyAttr()}>近 30 天</button>
          <button data-action="stats-filter" data-mode="all" class="${state.statsAllTime ? 'active' : ''}" ${reportBusyAttr()}>全部时间</button>
        </div>
        <button class="btn sm" data-action="report-refresh" ${reportBusyAttr()}>${busy ? '<span class="spin"></span>正在生成…' : '刷新报告'}</button>
        <button class="btn sm ghost" data-action="report-open">用系统浏览器打开</button>`;
    } else {
      controls = `<button class="btn sm" data-action="report-refresh" ${reportBusyAttr()}>${busy ? '<span class="spin"></span>正在运行分析…' : '运行分析'}</button>
        <button class="btn sm ghost" data-action="report-open">用系统浏览器打开</button>`;
    }
    $('#report-controls').innerHTML = controls;

    if (meta && meta.exists) {
      const cover = state.reportCover[kind] || (kind === 'stats' ? '以报告内 UTC 窗口为准' : '以报告内标注为准');
      $('#report-meta').innerHTML =
        `<span>生成时间 <b>${esc(meta.mtime || '—')}</b></span>` +
        `<span>数据覆盖 <b>${esc(cover)}</b></span>` +
        `<span>大小 <b>${fmtBytes(meta.size)}</b></span>` +
        `<span>来源 <b class="mono">${esc(meta.path)}</b></span>` +
        `<span>官方报告 · 隔离 WebView 内展示</span>`;
    } else {
      $('#report-meta').innerHTML = '<span>尚未生成官方报告文件</span>';
    }

    const emptyEl = $('#report-empty');
    const frame = $('#report-frame');
    const html = state.reportHtml[kind];
    const exists = meta && meta.exists;

    if (state.reportError) {
      emptyEl.classList.remove('hidden');
      emptyEl.innerHTML = `<div class="big-ico">!</div><h3>报告不可用</h3><p>${esc(state.reportError)}</p>
        <div class="row-actions"><button class="btn primary" data-action="report-refresh" ${reportBusyAttr()}>重试</button></div>`;
      frame.classList.add('hidden');
    } else if (html == null) {
      emptyEl.classList.remove('hidden');
      if (kind === 'stats') {
        const periodLabel = state.statsAllTime ? '--all-time' : `--days ${state.statsDays}`;
        emptyEl.innerHTML = `<div class="big-ico">▤</div><h3>${exists ? '正在载入用量统计报告…' : '尚未找到用量统计报告'}</h3>
          <p>点击「刷新报告」，本应用会调用官方命令 <code>caveman stats ${periodLabel} --out &lt;报告路径&gt;</code> 生成 <code>%USERPROFILE%\\.caveman\\reports\\caveman-stats.html</code>。报告为离线快照，不会自动跟随新流量刷新。</p>
          <div class="row-actions"><button class="btn primary" data-action="report-refresh" ${reportBusyAttr()}>刷新报告</button></div>`;
      } else {
        emptyEl.innerHTML = `<div class="big-ico">◔</div><h3>${exists ? '正在载入消耗分析报告…' : '尚未找到消耗分析报告'}</h3>
          <p>点击「运行分析」，本应用会调用官方命令 <code>caveman learn --json</code> 读取本机会话分析并生成 <code>%USERPROFILE%\\.caveman\\reports\\caveman-learn.html</code>。</p>
          <div class="row-actions"><button class="btn primary" data-action="report-refresh" ${reportBusyAttr()}>运行分析</button></div>`;
      }
      frame.classList.add('hidden');
    } else {
      emptyEl.classList.add('hidden');
      frame.classList.remove('hidden');
    }

    const loadingExisting = document.getElementById('report-loading');
    if (busy || state.reportLoading) {
      if (!loadingExisting) {
        const div = document.createElement('div');
        div.id = 'report-loading';
        div.className = 'report-loading';
        div.innerHTML = `<span class="spin"></span>正在${kind === 'stats' ? '生成用量统计' : '运行消耗分析'}…`;
        document.querySelector('.report-stage').appendChild(div);
      }
    } else if (loadingExisting) {
      loadingExisting.remove();
    }
  }

  async function loadReport(kind, silent) {
    if (!silent) state.reportError = null;
    try {
      const payload = await invoke('get_report', { kind });
      state.reportMeta[kind] = payload.file;
      state.reportHtml[kind] = payload.html;
      state.reportLoadedTs[kind] = payload.file && payload.file.exists ? payload.file.mtime_ts : null;
      if (state.reportKind === kind) {
        if (payload.html != null) $('#report-frame').srcdoc = payload.html;
        renderReports();
      }
    } catch (e) {
      if (!silent) {
        state.reportError = String(e);
        renderReports();
      }
    }
  }

  async function refreshReport() {
    if (state.reportBusy) return;
    const kind = state.reportKind;
    state.reportBusy = true;
    state.reportError = null;
    const coverLabel =
      kind === 'stats'
        ? (state.statsAllTime ? '全部时间（UTC，详见报告内窗口）' : `近 ${state.statsDays} 天（UTC，详见报告内窗口）`)
        : '由官方 learn 分析生成（以报告内标注为准）';
    renderReports();
    try {
      const payload = await invoke('refresh_report', {
        kind,
        days: state.statsAllTime ? null : state.statsDays,
        all_time: state.statsAllTime,
        allTime: state.statsAllTime,
      });
      state.reportMeta[kind] = payload.file;
      state.reportHtml[kind] = payload.html;
      state.reportCover[kind] = coverLabel;
      state.reportLoadedTs[kind] = payload.file && payload.file.exists ? payload.file.mtime_ts : null;
      state.reportBusy = false;
      if (payload.html != null) $('#report-frame').srcdoc = payload.html;
      renderReports();
      toast(kind === 'stats' ? '用量统计报告已更新' : '消耗分析已完成，报告已更新');
      doRefresh(false);
    } catch (e) {
      state.reportBusy = false;
      state.reportError = String(e);
      renderReports();
      toast(String(e), true);
    }
  }

  async function openReportExternal() {
    try {
      await invoke('open_report', { kind: state.reportKind });
    } catch (e) {
      toast(String(e), true);
    }
  }

  function switchReportTab(kind) {
    if (state.reportBusy || state.reportKind === kind) return;
    state.reportKind = kind;
    state.reportError = null;
    renderReports();
    loadReport(kind, false);
  }

  function applyStatsFilter(mode) {
    if (state.reportBusy) return;
    if (mode === 'all') {
      state.statsAllTime = true;
    } else {
      state.statsAllTime = false;
      state.statsDays = Number(mode) === 7 ? 7 : 30;
    }
    refreshReport();
  }

  // ───────────── render: modules ─────────────

  function moduleRowHtml(m, snap) {
    const toggling = state.pendingModule === m.id;
    const locked = isBusy() || toggling;
    const routingLocked = m.id === 'routing' && !m.on && !snap.signed_in;

    let chip = '';
    if (toggling) chip = '<span class="chip warn">正在修改…</span>';
    else if (m.on && m.active) chip = '<span class="chip ok">已启用</span>';
    else if (m.on && !m.active) chip = '<span class="chip warn">配置已启用 · 尚未接入</span>';
    else chip = '<span class="chip">已禁用</span>';

    let agentChip = '';
    if (m.on && m.codex === 'wired') agentChip = '<span class="chip ok">Codex 已接入</span>';
    else if (m.on && m.codex === 'not wired') agentChip = '<span class="chip warn">Codex 未接入</span>';

    let hint = '';
    if (m.id === 'routing') {
      if (snap.signed_in) {
        if (!m.active) hint = '<div class="module-hint">模型路由已登录，但尚未生效；可在终端查看 <code>caveman doctor codex</code>。</div>';
      } else if (m.on) {
        hint = '<div class="module-hint">需要登录 Caveman 账号后才会生效：在终端执行 <code>caveman login</code>（本应用不代登录）。</div>';
      } else {
        hint = '<div class="module-hint">当前不可用：需先登录 Caveman 账号（<code>caveman login</code>）后才能开启模型路由。</div>';
      }
    } else if (m.unavailable_reason) {
      hint = `<div class="module-hint">${esc(m.unavailable_reason)}</div>`;
    }

    const next = m.on ? 0 : 1;
    const disabled = locked || routingLocked;
    return `<div class="module-row">
      <div class="module-info">
        <div class="module-name">${esc(m.label)}<code>${esc(m.id)}</code>${chip}${agentChip}</div>
        <div class="module-desc">${esc(m.desc)}</div>
        ${hint}
      </div>
      <div class="module-ctrl">
        <button class="switch ${m.on ? 'on' : ''} ${toggling ? 'busy' : ''}" role="switch" aria-checked="${m.on}" aria-label="${esc(m.label)}开关"
          data-action="module-toggle" data-id="${esc(m.id)}" data-next="${next}" ${disabled ? 'disabled' : ''}></button>
      </div>
    </div>`;
  }

  function renderModules() {
    const el = $('#page-modules');
    const snap = state.snap;
    if (!snap) {
      el.innerHTML = `<div class="card"><div class="empty-big"><h3>正在读取模块状态…</h3></div></div>`;
      return;
    }
    if (snap.service.state === 'not_installed') {
      el.innerHTML = `<div class="card"><div class="empty-big"><div class="big-ico">⚙</div><h3>尚未安装 Caveman CLI</h3><p>安装后才能读取与切换压缩模块。请回到「概览」查看安装说明。</p></div></div>`;
      return;
    }

    const mods = snap.modules || [];
    const tele = snap.telemetry || { enabled: false, state: 'unknown' };
    const teleBusy = state.busy === 'telemetry';

    let listHtml = '';
    if (snap.modules_error && !mods.length) {
      listHtml = `<div class="usage-note err">${esc(snap.modules_error)}</div>`;
    } else if (!mods.length) {
      listHtml = '<div class="usage-note empty">未读取到模块状态。</div>';
    } else {
      listHtml = mods.map((m) => moduleRowHtml(m, snap)).join('');
    }

    const teleErr = snap.telemetry_error
      ? `<div class="usage-note err" style="margin-top:10px">${esc(snap.telemetry_error)}</div>`
      : '';

    const diagHtml = state.diagPreview
      ? `<pre class="diag-pre">${esc(state.diagPreview)}</pre>`
      : '';

    el.innerHTML = `<div class="grid-2">
      <div class="card">
        <div class="card-head-row">
          <div><h2>压缩模块</h2><p class="card-sub">状态读取自 <code>caveman status --json</code>；切换调用官方 <code>caveman on/off &lt;模块&gt;</code> 并回读真实状态，失败自动恢复显示。</p></div>
        </div>
        ${listHtml}
      </div>
      <div class="stack">
        <div class="card">
          <div class="card-head-row">
            <div><h2>遥测</h2><p class="card-sub">匿名使用遥测，帮助改进 Caveman；不包含会话内容。切换由你手动执行（<code>caveman telemetry on|off</code>），操作后回读校验。</p></div>
            <button class="switch ${tele.enabled ? 'on' : ''} ${teleBusy ? 'busy' : ''}" role="switch" aria-checked="${tele.enabled}" aria-label="遥测开关"
              data-action="telemetry-toggle" data-next="${tele.enabled ? 0 : 1}" ${isBusy() || teleBusy ? 'disabled' : ''}></button>
          </div>
          <div class="integ-row" style="border-top:0;padding-top:2px">
            <div class="integ-k">当前状态</div>
            <div class="integ-v"><div class="line">
              <span class="chip ${tele.enabled ? 'ok' : ''}">${tele.enabled ? '已开启' : '已关闭'}</span>
              <span class="chip">state: ${esc(tele.state || 'unknown')}</span>
              ${tele.source ? `<span class="chip mono">来源 ${esc(tele.source)}</span>` : ''}
            </div></div>
          </div>
          ${teleErr}
        </div>
        <div class="card">
          <div class="card-head-row">
            <div><h2>诊断</h2><p class="card-sub">一键生成并复制已脱敏的诊断文本：版本、Node/CLI 路径、服务与接入状态、模块状态、最近错误。不含 shutdown_token / instance_token / 账号凭据 / 会话内容。</p></div>
          </div>
          <div class="row-actions" style="margin-top:0">
            <button class="btn primary" data-action="copy-diagnostics" ${isBusy() ? 'disabled' : ''}>生成并复制诊断信息（已脱敏）</button>
            <button class="btn ghost" data-action="refresh" ${isBusy() ? 'disabled' : ''}>重新检测</button>
          </div>
          ${diagHtml}
        </div>
      </div>
    </div>`;
  }

  // ───────────── actions ─────────────

  function switchPage(page) {
    if (!PAGE_META[page]) return;
    state.page = page;
    render();
    if (page === 'reports') {
      const kind = state.reportKind;
      const snap = state.snap;
      const meta = state.reportMeta[kind] || (snap && snap.reports ? snap.reports[kind] : null);
      if (state.reportHtml[kind] == null || (meta && meta.exists && state.reportLoadedTs[kind] !== meta.mtime_ts)) {
        loadReport(kind, false);
      }
    }
  }

  async function startService() {
    if (isBusy()) return;
    if (state.snap && state.snap.service.port_conflict) {
      toast('端口被其他程序占用，未启动服务。', true);
      return;
    }
    const wasRunning = !!(state.snap && state.snap.service.state === 'running');
    state.busy = 'start';
    state.opMessage = null;
    state.pendingModule = null;
    render();
    try {
      const snap = await invoke('start_service');
      state.snap = snap;
      state.busy = null;
      const wired = snap.codex && snap.codex.wired;
      if (wasRunning) {
        state.opMessage = {
          kind: 'ok',
          text: wired
            ? 'Codex 接入已就绪（代理原本就在运行，已复用，未创建第二个实例）。请在「流量证据」确认是否有真实请求经过代理。'
            : '代理仍在运行，但 Codex 接入尚未生效，请查看下方提示。',
        };
      } else {
        state.opMessage = {
          kind: 'ok',
          text:
            '服务已启动并通过健康检查（127.0.0.1:8787）。' +
            (wired
              ? ' Codex 接入已就绪——接入配置存在不等于流量已走通，请在「流量证据」确认是否有真实请求经过代理。'
              : ' 但 Codex 尚未接入，请查看下方提示。'),
        };
      }
      render();
    } catch (err) {
      state.busy = null;
      state.opMessage = { kind: 'err', text: String(err) };
      try {
        state.snap = await invoke('get_state');
      } catch (_) {}
      render();
    }
  }

  function askStop() {
    if (isBusy()) return;
    openModal({
      title: '停止服务并恢复 Codex 直连？',
      body: `<p>停止服务会依次执行两步，均由官方 CLI 完成，操作前会备份 <code>~/.codex</code> 的配置与 hooks：</p>
        <ol>
          <li><b>解除 Codex 接入</b>：调用 <code>caveman disable codex</code>，还原 <code>~/.codex/config.toml</code> 为直连配置并移除 Caveman 的 hooks / MCP 条目（保留无关配置）。</li>
          <li><b>停止本地代理</b>：调用 <code>caveman stop</code>，向 127.0.0.1:8787 发送官方关闭请求（带本地令牌），等待代理排空并退出。</li>
        </ol>
        <div class="callout">正在进行的 Codex 请求可能受到影响而失败；已打开的 Codex 会话可能需要重启后才会改用直连。之后点击「启动服务」会自动重新接入并启动。</div>`,
      actions: [
        { label: '取消', dismiss: true, cls: 'ghost' },
        { label: '确认停止服务', id: 'confirm-stop', cls: 'danger' },
      ],
    });
  }

  async function stopService() {
    if (isBusy()) return;
    state.busy = 'stop';
    state.opMessage = null;
    render();
    try {
      const snap = await invoke('stop_service');
      state.snap = snap;
      state.busy = null;
      state.opMessage = {
        kind: 'ok',
        text: '服务已停止，Codex 已恢复直连（~/.codex 配置与 hooks 已还原，原文件备份在本应用数据目录）。',
      };
      render();
    } catch (err) {
      state.busy = null;
      state.opMessage = { kind: 'err', text: String(err) };
      try {
        state.snap = await invoke('get_state');
      } catch (_) {}
      render();
    }
  }

  async function toggleModule(id, nextOn) {
    if (isBusy()) return;
    state.busy = 'module';
    state.pendingModule = id;
    render();
    try {
      const snap = await invoke('set_module', { id, on: nextOn });
      state.snap = snap;
      state.busy = null;
      state.pendingModule = null;
      render();
      const m = (snap.modules || []).find((x) => x.id === id);
      if (m) {
        let text = `「${m.label}」已${m.on ? '开启' : '关闭'}`;
        if (m.on && !m.active) text += '（配置已启用，尚未接入）';
        toast(text);
      }
    } catch (err) {
      state.busy = null;
      state.pendingModule = null;
      try {
        state.snap = await invoke('get_state');
      } catch (_) {}
      render();
      toast(String(err), true);
    }
  }

  async function toggleTelemetry(nextOn) {
    if (isBusy()) return;
    state.busy = 'telemetry';
    render();
    try {
      const snap = await invoke('set_telemetry', { on: nextOn });
      state.snap = snap;
      state.busy = null;
      render();
      toast(snap.telemetry && snap.telemetry.enabled ? '遥测已开启（已回读确认）' : '遥测已关闭（已回读确认）');
    } catch (err) {
      state.busy = null;
      try {
        state.snap = await invoke('get_state');
      } catch (_) {}
      render();
      toast(String(err), true);
    }
  }

  async function copyText(text) {
    // WebView2 中 navigator.clipboard / execCommand 可能被拒绝；优先走后端原生剪贴板（UTF-16，无乱码）。
    try {
      await invoke('copy_to_clipboard', { text });
      return true;
    } catch (_) {}
    try {
      if (navigator.clipboard && window.isSecureContext) {
        await navigator.clipboard.writeText(text);
        return true;
      }
    } catch (_) {}
    try {
      const ta = $('#clip-fallback');
      ta.value = text;
      ta.focus();
      ta.select();
      const ok = document.execCommand('copy');
      ta.value = '';
      ta.blur();
      return ok;
    } catch (_) {
      return false;
    }
  }

  async function copyDiagnostics() {
    if (isBusy()) return;
    try {
      const text = await invoke('build_diagnostics');
      state.diagPreview = text;
      render();
      const ok = await copyText(text);
      toast(ok ? '已复制脱敏诊断信息到剪贴板' : '自动复制失败，请在下方预览中手动复制（Ctrl+A / Ctrl+C）', !ok);
    } catch (e) {
      toast('生成诊断信息失败：' + String(e), true);
    }
  }

  // ───────────── modal & quit ─────────────

  function openModal(opts) {
    $('#modal-title').textContent = opts.title;
    $('#modal-body').innerHTML = opts.body;
    $('#modal-actions').innerHTML = (opts.actions || [])
      .map((a) => {
        const action = a.dismiss ? 'modal-close' : 'modal-action';
        return `<button class="btn ${a.cls || ''}" data-action="${action}" data-modal="${esc(a.id || '')}">${esc(a.label)}</button>`;
      })
      .join('');
    $('#modal-mask').classList.remove('hidden');
  }

  function closeModal() {
    $('#modal-mask').classList.add('hidden');
    $('#modal-actions').innerHTML = '';
  }

  function askQuit() {
    if (isBusy()) return;
    const snap = state.snap;
    const running = snap && snap.service.state === 'running';
    if (running && snap.app_started) {
      openModal({
        title: '退出 Caveman 用量助手？',
        body: `<p>本应用启动的 Caveman 代理仍在运行（127.0.0.1:8787）。退出外壳时怎么处理？</p>
          <ul>
            <li><b>保留后台服务</b>：仅退出外壳，代理与 Codex 接入继续有效；下次打开应用会重新识别并复用。</li>
            <li><b>安全停止后退出</b>：自动解除 Codex 接入并停止代理（恢复直连）后再退出。</li>
          </ul>
          <div class="callout">无论选哪项，本应用都不会注册任何开机自启；下次开机后服务默认仍是停止状态，需要你手动启动。</div>`,
        actions: [
          { label: '取消', dismiss: true, cls: 'ghost' },
          { label: '保留后台服务，仅退出', id: 'quit-keep', cls: '' },
          { label: '安全停止后退出', id: 'quit-stop', cls: 'danger' },
        ],
      });
    } else if (running) {
      openModal({
        title: '退出 Caveman 用量助手？',
        body: '<p>当前运行中的 Caveman 代理由外部（非本应用）启动。退出外壳不会影响它，代理会继续在后台运行。</p>',
        actions: [
          { label: '取消', dismiss: true, cls: 'ghost' },
          { label: '退出外壳', id: 'quit-keep', cls: 'dark' },
        ],
      });
    } else {
      quitNow(false);
    }
  }

  async function quitNow(stop) {
    if (isBusy()) return;
    state.busy = 'quit';
    state.quitStops = stop;
    render();
    try {
      await invoke('quit_app', { stop_service: stop, stopService: stop });
      // 成功时应用随即退出，无需更新界面
    } catch (e) {
      state.busy = null;
      state.quitStops = false;
      render();
      toast(String(e), true);
      doRefresh(false);
    }
  }

  function handleModalAction(id) {
    if (id === 'confirm-stop') {
      closeModal();
      stopService();
    } else if (id === 'quit-keep') {
      closeModal();
      quitNow(false);
    } else if (id === 'quit-stop') {
      closeModal();
      quitNow(true);
    }
  }

  function onTrayAction(action) {
    if (action === 'start') startService();
    else if (action === 'stop') askStop();
    else if (action === 'quit') askQuit();
  }

  // ───────────── events ─────────────

  function onClick(e) {
    const t = e.target.closest('[data-action]');
    if (t) {
      const action = t.dataset.action;
      switch (action) {
        case 'nav':
          switchPage(t.dataset.page);
          break;
        case 'refresh':
          state.opMessage = null;
          if (state.page === 'reports') {
            loadReport(state.reportKind, false);
          }
          doRefresh(true, true);
          break;
        case 'start':
          startService();
          break;
        case 'ask-stop':
          askStop();
          break;
        case 'install-help':
          state.showInstallHelp = !state.showInstallHelp;
          render();
          break;
        case 'report-tab':
          switchReportTab(t.dataset.kind);
          break;
        case 'stats-filter':
          applyStatsFilter(t.dataset.mode);
          break;
        case 'report-refresh':
          refreshReport();
          break;
        case 'report-open':
          openReportExternal();
          break;
        case 'module-toggle':
          toggleModule(t.dataset.id, t.dataset.next === '1');
          break;
        case 'telemetry-toggle':
          toggleTelemetry(t.dataset.next === '1');
          break;
        case 'copy-diagnostics':
          copyDiagnostics();
          break;
        case 'modal-close':
          closeModal();
          break;
        case 'modal-action':
          handleModalAction(t.dataset.modal);
          break;
        default:
          break;
      }
      return;
    }
    if (e.target && e.target.id === 'modal-mask' && !isBusy()) closeModal();
  }

  function init() {
    document.addEventListener('click', onClick);
    listen('state-refreshed', (ev) => {
      if (!isBusy() && ev.payload) applySnap(ev.payload, true);
    });
    listen('tray-action', (ev) => onTrayAction(ev.payload));
    window.addEventListener('focus', () => {
      if (!isBusy()) doRefresh(false);
    });
    document.addEventListener('visibilitychange', () => {
      if (!document.hidden && !isBusy()) doRefresh(false);
    });
    window.addEventListener('keydown', (e) => {
      if (e.key === 'Escape' && !isBusy()) closeModal();
    });

    render();
    doRefresh(true, true);
    setInterval(() => {
      if (!isBusy() && !document.hidden) doRefresh(false);
    }, 30000);
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', init);
  } else {
    init();
  }
})();
