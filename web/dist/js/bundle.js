/* 基础工具、API 封装与登录。由 index.html 以 <script src="/js/core.js"> 引入，
 * 经 STATIC_ASSETS 静态路由下发。经典 script 按骨架里的引用顺序执行且共享
 * 全局词法作用域：后面文件的顶层语句直接引用这里的绑定（const/let 不提升），
 * 骨架里的引用顺序不能动。 */
/* 去掉旧书签里的口令参数，避免页面继续携带它。原来是 index.html 头部的
 * 内联 <script>，改成 CSP `script-src 'self'` 之后内联脚本会被拦，挪到这里
 * （bundle 在页尾执行，这一步只是一次 URL 清理，不依赖执行时机）。 */
(() => {
  const url = new URL(location.href);
  if (url.searchParams.has('token')) {
    url.searchParams.delete('token');
    try { history.replaceState(null, '', url.href); }
    catch (_) { location.replace(url.href); }
  }
})();
const $ = id => document.getElementById(id);
/* 地图和 Canvas 上的颜色也要走令牌，但 Leaflet 是把 color 写进 SVG 的属性里，
   那里 var() 不生效，所以在运行期把令牌解析成真实色值再传进去。 */
const tok = n => getComputedStyle(document.documentElement).getPropertyValue(n).trim();
/* 验证过的控制台口令保存在当前标签页，并通过 X-Pace-Token 请求头传递。 */
const CONSOLE_TOKEN_KEY = 'pace_console_token';
let consoleToken = '';
try {
  sessionStorage.removeItem('pf_token'); // 旧版曾直接保存网址中的口令
  consoleToken = sessionStorage.getItem(CONSOLE_TOKEN_KEY) || '';
} catch (_) {}
function rememberConsoleToken(token) {
  consoleToken = token;
  try {
    if (token) sessionStorage.setItem(CONSOLE_TOKEN_KEY, token);
    else sessionStorage.removeItem(CONSOLE_TOKEN_KEY);
  } catch (_) {}
}
const authHeaders = () => (consoleToken ? { 'X-Pace-Token': consoleToken } : {});
/* 单个请求的超时：上游挂起时 fetch 会一直挂着，按钮停在 busy 态无法恢复；
   到点主动 abort，抛出明确的超时文案，而不是无限等待。
   取值要盖住最慢的合法请求：批量跑/单场提交里包含路网与瓦片拉取，串行时
   可能几十秒才返回。定太短（60s）会把"服务端还在提交、前端已判超时"变成
   用户重试导致的重复提交。 */
const API_TIMEOUT_MS = 180000;
const api = async (url, opt) => {
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), API_TIMEOUT_MS);
  let r;
  try {
    r = await fetch(url, {
      ...(opt || {}),
      mode: 'same-origin',
      signal: ctrl.signal,
      headers: { ...authHeaders(), ...((opt && opt.headers) || {}) }
    });
  } catch (e) {
    clearTimeout(timer);
    if (e && e.name === 'AbortError') throw new Error('请求超时：后端长时间无响应，请刷新重试');
    throw new Error('网络请求失败：' + ((e && e.message) || e));
  }
  clearTimeout(timer);
  // 非 JSON 响应（网关错误页、空体、被代理截断）不能让 `r.json()` 抛
  // SyntaxError——那句 "Unexpected token u in JSON at position 0" 用户看不懂。
  // 把状态码和 content-type 带出来，至少能判断是「服务挂了」还是「路由错了」。
  const j = await r.json().catch(() => null);
  if (!j) {
    const error = new Error(`HTTP ${r.status}：响应不是 JSON（${r.headers.get('content-type') || '无 content-type'}）`);
    if (!r.ok) error.status = r.status;
    throw error;
  }
  if (!r.ok || !j.ok) {
    const error = new Error(j.error || '请求失败');
    error.status = r.status;
    error.kind = j.kind;
    throw error;
  }
  return j.data;
};
/* 按钮进入/退出「进行中」态：禁用 + 转圈，避免连点重复提交 */
const busy = (btn, on) => { if (btn) { btn.classList.toggle('busy', on); btn.disabled = on; } };

/* 构建号：从 /api/health 取真实版本号。
   原来这里写死 `9077a37 · 11-06 09:34`，早就和 HEAD 对不上了。
   纯静态预览（没起服务）时请求会失败，保持「本地控制台」不变。 */
(async () => {
  try {
    const r = await fetch('/api/health', { cache: 'no-store' });
    const j = await r.json();
    const v = j && (j.version || (j.data && j.data.version));
    if (!v) return;
    const text = `v${v} · 本地控制台`;
    ['buildTag', 'loginTag'].forEach(id => { const el = $(id); if (el) el.textContent = text; });
  } catch (_) { /* 无后端：留默认文案 */ }
})();

/* ---------- 登录 ---------- */
$('btn').onclick = async () => {
  const u = $('u').value.trim(), p = $('p').value;
  if (!u || !p) return setMsg('手机号和密码都要填', 'err');
  $('btn').disabled = true;
  setMsg('登录中…');
  try {
    const me = await api('/api/login', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ username: u, password: p })
    });
    $('p').value = '';
    enter(me);
  } catch (e) {
    setMsg(e.message, 'err');
  } finally {
    $('btn').disabled = false;
  }
};
$('p').onkeydown = e => { if (e.key === 'Enter') $('btn').click(); };
function setMsg(t, cls) { const m = $('msg'); m.textContent = t; m.className = 'msg ' + (cls || ''); }

/* ---------- 进入主界面 ---------- */
function enter(me) {
  $('login').style.display = 'none';
  $('app').style.display = 'block';
  $('ava').textContent = (me.name || me.username || '?').slice(0, 1);
  $('uname').textContent = me.name || me.username;
  $('uinfo').textContent = [me.campus_name, me.depart, me.grade_class].filter(Boolean).join(' · ') || '—';
  initMap();
  loadRecords();
  loadEgress();
}

/* 出口 IP 自检（#10）：亮出提交时服务端用的公网出口 IP，不伪造、不选路。
   IP 字符串来自外部接口，只走 textContent/title，不进 innerHTML。
   失败显示「出口未知」——它是自检项，不影响提交，也不弹错。 */
async function loadEgress() {
  const t = $('egressTag');
  if (!t) return;
  try {
    const j = await api('/api/egress-ip');
    if (j && j.ok) {
      t.textContent = '出口 ' + j.ip;
      t.title = '提交出口 IP（探测源 ' + j.source + '）。归属地和学校不在同城时，记录的 IP 特征会异常——同类工具成片被封的直接原因。';
    } else {
      t.textContent = '出口未知';
      t.title = '公网出口探测失败（不影响提交，可忽略；有代理或断外网时常见）';
    }
  } catch (_) {
    t.textContent = '出口未知';
    t.title = '公网出口探测失败（不影响提交，可忽略）';
  }
}
$('logout').onclick = async () => {
  // 退出登录 = 让服务端 token 失效 + 清本地登录态。
  // 账号和存盘密码都留着，下次打开页面点「重登」即可，不用重新输密码。
  const btn = $('logout');
  btn.disabled = true;
  btn.textContent = '退出中…';
  try {
    const r = await api('/api/logout', {
      method: 'POST',
      cache: 'no-store'
    });
    // 服务端可能没确认（网络/接口失败）。本地照清，但得让用户知道会话
    // 还活着——不说一声，半小时内重登就会撞 10121 锁一小时。
    if (!r.remoteLogout) {
      alert('本地已退出，但服务端没有确认（网络或接口失败）。\n半小时内别重登，否则可能被锁一小时。');
    }
  } catch (e) {
    alert('退出登录失败：' + e.message);
    btn.disabled = false;
    btn.textContent = '退出登录';
    return;
  }
  // 清掉本地残留，避免任何 form/地图状态带回来
  try { localStorage.clear(); sessionStorage.clear(); } catch (_) {}
  rememberConsoleToken(consoleToken);
  location.replace(location.origin + location.pathname);
};
$('reload').onclick = loadRecords;

$('rMode').onchange = () => {
  const v = $('rMode').value;
  $('laneWrap').style.display = v === 'stadium' ? '' : 'none';
  $('drawWrap').style.display = v === 'draw' ? '' : 'none';
  if (v === 'draw') {
    // 手绘必须看得见地图，滚过去并确保地图已初始化
    initMap();
    setTimeout(() => {
      initDrawing();
      $('map').scrollIntoView({ behavior: 'smooth', block: 'center' });
      if (map) map.invalidateSize();
    }, 60);
    setOut('已切到手绘：在地图上按住拖动画出路线，画完点「用这条轨迹」');
  } else {
    setDrawMode(false);
    if (v === 'stadium') {
      setOut('已切到操场绕圈：按服务端点位编号生成');
    } else if (v === 'stadium_spatial') {
      setOut('已切到空间顺序：沿操场周围的点位顺序绕圈；需在线预演，成绩可能受点位顺序规则影响');
    } else {
      setOut('已切到自动规划：算法按围栏和点位算路线');
    }
  }
};

/* ---------- 时长自动生成 ----------
 * 每次都 12:00 整，时长一模一样，一眼就是脚本。改成按配速区间随机：
 *   duration(分) = 距离(km) × 配速(分/km)，配速在 [min, max] 里均匀取
 * 5.5~6.6 分/km 跑 2 km 就是 11:00~13:12，天然浮动。
 */
function paceRange() {
  const a = parseFloat($('rPaceMin').value);
  const b = parseFloat($('rPaceMax').value);
  const lo = Number.isFinite(a) && a >= 2 && a <= 12 ? a : 5.5;
  const hi = Number.isFinite(b) && b >= 2 && b <= 12 ? b : 6.6;
  return [Math.min(lo, hi), Math.max(lo, hi)];
}

function autoDur(dist) {
  const [lo, hi] = paceRange();
  const pace = lo + Math.random() * (hi - lo);
  // 落到 1 秒粒度，看起来就是真跑出来的
  return Math.max(3, Math.round(dist * pace * 60) / 60);
}

function fmtPaceMin(v) {
  if (!(v > 0)) return '—';
  const m = Math.floor(v), sec = Math.round((v - m) * 60);
  return m + "'" + String(sec).padStart(2, '0') + '"';
}

/// 取本次要用的时长（分钟）。勾了自动就现随机一个并回填输入框。
function readDur(dist) {
  if (!$('rAutoDur').checked) return parseFloat($('rDur').value) || 0;
  const d = autoDur(dist);
  $('rDur').value = d.toFixed(2);
  return d;
}

/// 海拔区间：两个都填、且上界大于下界 1m 以上才发。
/// 后端 parse_alt_range 会再校验一次，这里只是不把明显没意义的请求发出去。
function altBody() {
  const lo = parseFloat($('rAltMin').value);
  const hi = parseFloat($('rAltMax').value);
  if (!isFinite(lo) || !isFinite(hi) || hi <= lo + 1) return {};
  return { altMin: lo, altMax: hi };
}

function syncDurHint() {
  const auto = $('rAutoDur').checked;
  $('rDur').readOnly = auto;
  if (auto) {
    const dist = parseFloat($('rDist').value) || 2;
    const [lo, hi] = paceRange();
    $('durHint').textContent = `（${fmtPaceMin(lo)}~${fmtPaceMin(hi)}/km → ${(dist * lo).toFixed(1)}~${(dist * hi).toFixed(1)} 分）`;
  } else {
    $('durHint').textContent = '';
  }
}

['rAutoDur', 'rPaceMin', 'rPaceMax', 'rDist'].forEach(id => {
  const el = $(id);
  if (el) {
    el.oninput = syncDurHint;
    el.onchange = syncDurHint;
    // 改目标距离时，手绘面板那行「还差 X m」也要跟着变，
    // 不然用户画完再去调距离，看到的还是旧差值。
    el.addEventListener('input', () => { if (strokes.length) redrawStrokes(); });
  }
});
syncDurHint();

$('planBtn').onclick = async () => {
  let st = null;
  try { st = await resolveStartAt(); } catch (e) { if (e.message !== '已取消') setOut(e.message, true); return; }
  const dist = parseFloat($('rDist').value);
  const dur = readDur(dist);
  const stepsRaw = $('rSteps').value.trim();
  const steps = stepsRaw === '' ? null : parseInt(stepsRaw, 10);
  if (!(dist > 0) || !(dur > 0)) return setOut('距离和时长要填正数', true);

  const btn = $('planBtn');
  busy(btn, true);
  setOut('生成中…');
  try {
    const r = await api('/api/plan', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        distance: dist, duration: dur,
        steps: (Number.isFinite(steps) && steps > 0) ? steps : 0,
        mode: $('rMode').value, lane: parseInt($('rLane').value, 10) || 1,
        preferRoads: !$('rNoRoads').checked,
        sportType: parseInt($('rRunMode').value, 10) || 1,
        runMode: (parseInt($('rRunMode').value, 10) || 1) === 1 ? 1 : 2,
        startAtMs: (st ? st.startMs : undefined),
        ...locBody(),
        ...endBody(),
        customPath: $('rMode').value === 'draw'
          ? (() => { const m = useDrawing(); return m && m.length >= 2 ? m : undefined; })()
          : undefined
      })
    });
    setOut('');
    const modeTxt = {
      free: '自由路线', draw: '手绘轨迹',
      stadium: '操场绕圈（点位编号）',
      stadium_spatial: '操场绕圈（空间顺序）'
    }[$('rMode').value] || '自由路线';
    const acTxt = r.stepAutocorr != null
      ? `${r.stepAutocorr.toFixed(3)} ${r.stepAutocorr < 0.1 ? '(偏低)' : '(正常)'}`
      : '-';
    const issueHtml = (r.issues && r.issues.length)
      ? r.issues.map(t => {
          const cls = t.includes('致命') ? 'err' : (t.includes('警告') ? 'warn' : '');
          return `<div class="msg ${cls}" style="margin-top:4px">${esc(t)}</div>`;
        }).join('')
      : '<div class="msg" style="margin-top:6px">自检全部通过</div>';
    const policyHtml = r.policy
      ? `<div class="kv"><span>规则最小里程</span><b>${r.policy.minDistance} m</b></div>
         <div class="kv"><span>规则有效时长</span><b>${r.policy.validTime} s</b></div>`
      : '';
    const fenceHtml = r.fence
      ? `<div class="kv"><span>围栏</span><b class="${r.fence.fallback ? 'warn' : 'ok'}">${esc(r.fence.name)}${r.fence.fallback ? `（兜底 ${Math.round(r.fence.distance)}m）` : ''}</b></div>`
      : '<div class="kv"><span>围栏</span><b class="warn">未取到</b></div>';
    const spatialNote = $('rMode').value === 'stadium_spatial'
      ? '<div class="msg warn">空间顺序可能与服务端点位编号顺序不同；请核对预演地图与结果。</div>'
      : '';
    const cpHtml = r.checkpointTotal != null
      ? `<div class="kv"><span>打卡点</span><b class="${r.checkpointPassed === r.checkpointTotal ? 'ok' : 'err'}">${r.checkpointPassed || 0} / ${r.checkpointTotal} 经过</b></div>`
      : '';
    $('planOut').innerHTML = `
      <div class="kv"><span>模式</span><b>${r.online ? '已连服务端' : '本地合成'} · ${modeTxt}</b></div>
      ${fenceHtml}
      ${cpHtml}
      ${spatialNote}
      ${policyHtml}
      <div class="kv"><span>实际里程</span><b>${r.actualLength} m</b></div>
      <div class="kv"><span>轨迹点数</span><b>${r.pointCount}</b></div>
      <div class="kv"><span>地图</span><b class="ok">${r.coords && r.coords.length ? `已画 ${r.coords.length} 点（取消勾选「预览轨迹」可隐藏）` : '没有轨迹点可画'}</b></div>
      <div class="kv"><span>时间桶</span><b>${r.bucketCount}</b></div>
      <div class="kv"><span>平均步频</span><b>${(r.avgCadence ?? 0).toFixed(1)} 步/分</b></div>
      <div class="kv"><span>步数自相关</span><b>${acTxt}</b></div>
      ${(() => {
        // 实际走的支路。请求里选「操场绕圈」不代表真绕成操场——打卡点不像
        // 操场时算法会退回路线规划，不显示出来用户会以为自己跑的是标准跑道。
        if (!r.trackMode) return '';
        const m = { stadium: '操场绕圈（点位编号）', stadium_spatial: '操场绕圈（空间顺序）', route: '围栏路线', draw: '手绘轨迹' }[r.trackMode] || r.trackMode;
        const warn = r.stadiumFallback;
        return `<div class="kv"><span>实际路线</span><b class="${warn ? 'err' : 'ok'}">${esc(m)}${warn ? '（操场判定失败，已退回路线规划）' : ''}</b></div>`;
      })()}
      <div class="kv"><span>自检</span><b class="${r.blocked ? 'err' : 'ok'}">${esc(r.issueSummary)}</b></div>
      ${issueHtml}
      ${r.logs && r.logs.length ? `<details style="margin-top:8px"><summary style="cursor:pointer;color:var(--dim)">流程日志（${r.logs.length} 条）</summary><pre class="mono" style="font-size:11px;max-height:200px;overflow:auto;white-space:pre-wrap">${esc(r.logs.join('\n'))}</pre></details>` : ''}
      <div class="note">${esc(r.note)}</div>`;
    drawPreview(r.coords, r.fence, r.checkpoints);
  } catch (e) {
    setOut(e.message, true);
  } finally {
    busy(btn, false);
  }
};
/* ---------- 记分跑：学期进度 ---------- */
$('semBtn').onclick = async () => {
  const btn = $('semBtn');
  btn.disabled = true;
  $('semOut').innerHTML = '<div class="hint"><span class="spin"></span> 查询中…</div>';
  try {
    const r = await api('/api/semester');
    if (r.summaryError) {
      $('semOut').innerHTML = `<div class="msg err">${esc(r.summaryError)}</div>`;
      return;
    }
    const sm = r.summary || {};
    const g = r.goal || {};
    const done = sm.semesterValidDis || 0;
    const target = g.targetDis || 0;
    const pct = target > 0 ? Math.min(100, done / target * 100) : 0;
    $('semOut').innerHTML = `
      <div class="kv"><span>学期</span><b>${esc(sm.sname || '—')}</b></div>
      <div class="kv"><span>有效里程</span><b>${(done/1000).toFixed(2)} km</b></div>
      <div class="kv"><span>累计里程</span><b>${((sm.semesterDis||0)/1000).toFixed(2)} km</b></div>
      ${(g.goalMethod === 2 && !(sm.semesterCount || 0)) ? `
      <div class="kv"><span>次数</span><b class="warn">本校按里程考核，服务端不统计次数</b></div>` : `
      <div class="kv"><span>有效次数</span><b>${sm.semesterValidCount || 0} 次</b></div>
      <div class="kv"><span>累计次数</span><b>${sm.semesterCount || 0} 次</b></div>`}
      <div class="kv"><span>有效率</span><b class="${(sm.validRatio||0) < 0.9 ? 'warn' : 'ok'}">${((sm.validRatio||0)*100).toFixed(1)}%</b></div>
      ${target > 0 ? `
        <div class="kv"><span>目标</span><b>${(target/1000).toFixed(1)} km / ${g.targetCount || 0} 次</b></div>
        <div class="kv"><span>还差</span><b class="${pct >= 100 ? 'ok' : 'warn'}">${Math.max(0, (target-done)/1000).toFixed(2)} km</b></div>
        <div class="kv"><span>学期剩余</span><b class="${g.daysLeft < 7 ? 'err' : ''}">${g.daysLeft >= 0 ? g.daysLeft + ' 天' : '已结束'}</b></div>
        <div style="margin-top:10px;height:8px;background:var(--line-soft);border-radius:4px;overflow:hidden">
          <div style="width:${pct}%;height:100%;background:${pct>=100?'var(--ok)':'var(--accent)'}"></div>
        </div>
        <div class="hint" style="margin-top:6px">完成 ${pct.toFixed(1)}%</div>
      ` : '<div class="hint" style="margin-top:8px">未取到学期目标</div>'}
      ${r.goalError ? `<div class="msg warn" style="margin-top:6px">${esc(r.goalError)}</div>` : ''}`;
  } catch (e) {
    $('semOut').innerHTML = `<div class="msg err">${esc(e.message)}</div>`;
  } finally {
    btn.disabled = false;
  }
};


;
/* 真跑生成、账号管理、起点时间。加载顺序约束见 js/core.js 头注释。 */
/* ---------- 真跑 ---------- */
$('runBtn').onclick = async () => {
  const dist = parseFloat($('rDist').value);
  const dur = readDur(dist);
  if (!(dist > 0) || !(dur > 0)) return setOut('距离和时长要填正数', true);
  const mode = parseInt($('rRunMode').value, 10) || 1;
  const modeName = {1: '记分跑', 4: '户外跑'}[mode] || '记分跑';
  let st = null;
  try { st = await resolveStartAt(); } catch (e) { if (e.message !== '已取消') setOut(e.message, true); return; }
  const when = st ? `${st.startText} ~ ${st.stopText}` : '现在开始';
  const spatialCaution = $('rMode').value === 'stadium_spatial'
    ? '\n空间顺序可能与点位编号顺序不同，记录可能无效。'
    : '';
  if (!confirm(`确认提交 ${modeName}：${dist} km / ${dur} 分钟？\n时间：${when}${spatialCaution}\n\n提交后 10 分钟内不能再跑。`)) return;

  const btn = $('runBtn');
  busy(btn, true);
  setOut('提交中，别关页面…');
  try {
    const r = await api('/api/run', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        distance: dist, duration: dur,
        // 户外跑（自由跑）走 runMode=2 策略（无时段限制）；记分跑 runMode=1。
        runMode: mode === 1 ? 1 : 2,
        // 跑法选什么就发什么：1 记分跑 / 4 户外跑（自由跑，实测同一类）。
        sportType: mode,
        mode: $('rMode').value,
        lane: parseInt($('rLane').value, 10) || 1,
        preferRoads: !$('rNoRoads').checked,
        ...altBody(),
        startAtMs: (st ? st.startMs : undefined),
        ...locBody(),
        ...endBody(),
        // 手绘模式把坐标带上；后端按 WGS84 解析并转 BD-09
        customPath: $('rMode').value === 'draw'
          ? (() => {
              const m = useDrawing();
              return m && m.length >= 2 ? m : undefined;
            })()
          : undefined
      })
    });
    setOut('');
    $('planOut').innerHTML = `
      <div class="msg ok" style="font-size:15px;font-weight:600">
        ${r.submitted ? '✓ 提交成功' : '未提交'}</div>
      <div class="kv"><span>记录 id</span><b>${esc(r.recordId ?? '—')}</b></div>
      <div class="kv"><span>里程</span><b>${r.distance} m</b></div>
      <div class="kv"><span>步数</span><b>${r.steps}</b></div>
      <div class="kv"><span>步频</span><b>${(r.cadence||0).toFixed(1)} 步/分</b></div>
      <div class="kv"><span>明细 key</span><b>${r.obsKeys || 0} 个已上传</b></div>
      ${r.logs && r.logs.length ? `<details style="margin-top:8px"><summary style="cursor:pointer;color:var(--dim)">流程日志</summary><pre class="mono" style="font-size:11px;max-height:240px;overflow:auto;white-space:pre-wrap">${esc(r.logs.join('\n'))}</pre></details>` : ''}`;
    loadRecords();
  } catch (e) {
    setOut(e.message, true);
    $('planOut').innerHTML = `<div class="msg err">提交失败</div><pre class="mono" style="font-size:11px;white-space:pre-wrap;max-height:300px;overflow:auto">${esc(e.message)}</pre>`;
  } finally {
    busy(btn, false);
  }
};

function setOut(t, err) {
  const o = $('planOut');
  // 入参都是纯文本（静态提示或异常文案），在这里统一转义，避免调用方漏包
  o.innerHTML = t ? `<div class="msg ${err ? 'err' : ''}">${esc(t)}</div>` : '';
}
let lastCheckpoints = [];
let lastFence = null;
// 预览轨迹单独一层，默认不上图（见 drawPreview）
let trackLayer = null;

/// 围栏环 → 底图坐标（GCJ-02）。
///
/// 后端 `Fence.ring` 统一是 **BD-09**（服务端下发 lat/lng 时按百度系解释，
/// 只有 `glat/glon` 那套会先转 BD-09）。而这里铺的是高德瓦片，Leaflet 的
/// latlng 数值就是 GCJ-02——直接把 BD-09 塞进去，整圈围栏会偏出去几百米，
/// 看着像「围栏飘了」。所以后端两个接口都额外给了 `ringGcj` /
/// `allPolygonsGcj`，这里优先用；老响应没有这个字段时才退回 `ring`
/// （那时会偏，但至少画得出来）。
function fenceRing(f) {
  if (!f) return [];
  if (Array.isArray(f.ringGcj) && f.ringGcj.length) return f.ringGcj;
  return f.ring || [];
}

/// 围栏是否已经从 BD-09 转到了底图坐标。用来在界面上区分
/// 「偏是因为数据没转」和「偏是因为围栏本身就这样」。
function fenceIsGcj(f) {
  return !!(f && Array.isArray(f.ringGcj) && f.ringGcj.length);
}

  // ── 网络出口（代理） ──────────────────────────────────────────────
  // 保存后重建所有 client，提交链路下一次请求就走新出口；探测接口本身仍直连。
  async function egLoad() {
    try {
      const d = await api('/api/egress-ip');
      $('egIp').textContent = d.ok ? `${d.ip}（${d.source}）` : '未知';
      $('egProxy').textContent = d.proxy || '未设置（直连）';
      $('egProxy').className = d.proxy ? 'ok' : 'hint';
    } catch (e) {
      $('egIp').textContent = '读取失败';
    }
  }
  async function egSave(proxy) {
    try {
      const d = await api('/api/egress', {
        method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ proxy })
      });
      $('egMsg').className = 'msg ok';
      $('egMsg').textContent = `${d.note}（重建 ${d.rebuilt} 个会话）`;
      await egLoad();
    } catch (e) {
      $('egMsg').className = 'msg err';
      $('egMsg').textContent = '保存失败：' + e.message;
    }
  }
  if ($('egInput')) {
    $('egSave').onclick = () => {
      const v = $('egInput').value.trim();
      $('egMsg').textContent = '';
      egSave(v || null);
    };
    $('egProbe').onclick = () => { egLoad(); };
    egLoad();
  }

  // ── 设备机型（按品牌分组的两个下拉） ──────────────────────────────
  // 品牌 → 机型 两级联动，平台单独一个下拉（内置 17 条）。
  // 只改 cpuModel，不动 device_id；映射按账号落在本机。
  const DEV = { brands: [], platforms: [], model: '' };
  function devRender(d) {
    DEV.model = d.model || '';
    $('devCpu').textContent = d.cpuModel || 'arm64-v8a';
    const hit = d.catalogHit;
    $('devSrc').textContent = d.model
      ? `${d.model}${hit ? ` · ${hit.brand} ${hit.name}` : '（官方目录未收录）'}`
      : '未设置（ABI 兜底）';
    $('devSrc').className = d.abiFallback ? 'hint' : 'ok';
  }
  function devFillSelect(el, placeholder, items, labelOf, valueOf) {
    el.innerHTML = '';
    el.appendChild(new Option(placeholder, ''));
    for (const it of items) el.appendChild(new Option(labelOf(it), valueOf(it)));
  }
  async function devInit() {
    try {
      const d = await api('/api/device');
      DEV.brands = d.brands || [];
      DEV.platforms = d.platforms || [];
      devRender(d);
      devFillSelect($('devBrand'), '品牌…', DEV.brands,
        b => `${b.name}（${b.count}）`, b => b.name);
      devFillSelect($('devPlatformSel'), '平台（可选）', DEV.platforms,
        p => `${p.name}（${p.code} → ${p.soc}）`, p => p.code);
      // 当前机型所属品牌预选，省得每次重新找
      if (d.catalogHit) {
        const opt = [...$('devBrand').options].find(o => o.value.toLowerCase() === String(d.catalogHit.brand).toLowerCase());
        if (opt) { $('devBrand').value = opt.value; await devPickBrand(opt.value); }
      }
    } catch (e) {
      $('devMsg').className = 'msg err';
      $('devMsg').textContent = '读取机型列表失败：' + e.message;
    }
  }
  async function devPickBrand(brand) {
    const sel = $('devModel');
    if (!brand) { devFillSelect(sel, '先选品牌', [], () => '', () => ''); return; }
    sel.innerHTML = '';
    sel.appendChild(new Option('加载中…', ''));
    try {
      const d = await api('/api/device?brand=' + encodeURIComponent(brand));
      devFillSelect(sel, '机型…', d.results || [],
        r => `${r.name} · ${r.model}`, r => r.model);
    } catch (e) {
      devFillSelect(sel, '读取失败', [], () => '', () => '');
      $('devMsg').className = 'msg err';
      $('devMsg').textContent = e.message;
    }
  }
  async function devSave(model, platform) {
    try {
      const d = await api('/api/device', {
        method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ model, platform: platform || undefined })
      });
      devRender(d);
      $('devMsg').className = 'msg ok';
      $('devMsg').textContent = d.note || '已保存';
    } catch (e) {
      $('devMsg').className = 'msg err';
      $('devMsg').textContent = '保存失败：' + e.message;
    }
  }
  if ($('devBrand')) {
    // 搜索直接用目录检索，输什么都在列表里出现；清空就回到按品牌浏览。
    let devTimer = null;
    $('devSearch').oninput = () => {
      clearTimeout(devTimer);
      const q = $('devSearch').value.trim();
      devTimer = setTimeout(async () => {
        if (!q) { await devPickBrand($('devBrand').value); return; }
        try {
          const d = await api('/api/device?q=' + encodeURIComponent(q));
          devFillSelect($('devModel'), '搜索结果', d.results || [],
            r => `${r.name} · ${r.model}`, r => r.model);
        } catch (e) {
          $('devMsg').className = 'msg err';
          $('devMsg').textContent = e.message;
        }
      }, 300);
    };
    $('devBrand').onchange = () => { $('devSearch').value = ''; devPickBrand($('devBrand').value); };
    $('devApply').onclick = () => {
      const model = $('devModel').value;
      if (!model) { $('devMsg').className = 'msg err'; $('devMsg').textContent = '先选一个机型'; return; }
      devSave(model, $('devPlatformSel').value);
    };
    $('devClear').onclick = () => {
      $('devMsg').textContent = '';
      devSave(null);
    };
    devInit();
  }

function drawPreview(coords, fence, checkpoints) {
  if (!map) return;
  // 后端在手绘、操场、部分预览分支返回的是 `checkpoints: []`——空数组在 JS 里
  // 是 truthy，原来这句会把「查围栏/点位」已经拿到的点位整个覆盖成空，
  // 图上点位全消失、手绘面板的「点位 N/M」也归零。只有非空点集才算新状态。
  if (Array.isArray(checkpoints) && checkpoints.length) lastCheckpoints = checkpoints;
  const cps = lastCheckpoints;
  if (fence) lastFence = fence;
  if (previewLayer) { map.removeLayer(previewLayer); previewLayer = null; }

  const group = L.featureGroup();

  // 围栏
  const fring = fenceRing(fence);
  if (fring.length >= 3) {
    const poly = L.polygon(fring, {
      color: tok('--warn'), weight: 2, fillOpacity: 0.05, dashArray: '6 4'
    }).bindPopup('围栏：' + esc(fence.name) +
      (fenceIsGcj(fence) ? '' : '<br><span style="color:var(--danger)">坐标系未转换，可能整体偏移</span>'));
    group.addLayer(poly);
  }

  // 轨迹单独一层，默认不显示。
  // 原来它跟围栏、打卡点挤在同一个 group 里，规划完就一直挂着，切记录也
  // 不消失，叠两三条就看不见底下的路。
  if (trackLayer) { map.removeLayer(trackLayer); trackLayer = null; }
  if (coords && coords.length) {
    trackLayer = L.layerGroup();
    L.polyline(coords, { color: tok('--accent'), weight: 4, opacity: 0.9 }).addTo(trackLayer);
    // 生成成功就把线亮出来：这个复选框默认不勾，用户点完「生成轨迹」只看到
    // 自检通过、地图上一片空白，会以为生成失败（#2 报的就是这个）。想隐藏
    // 再取消勾选即可，下一次生成会重新亮。
    const cbTrack = $('showTrack');
    if (cbTrack && !cbTrack.checked) cbTrack.checked = true;
    trackLayer.addTo(map);
  }

  // 打卡点
  if (cps && cps.length) {
    for (const c of cps) {
    
  // 高德瓦片是 GCJ-02 网格，所以打点要用 gcjLat/gcjLng（/api/plan 两个
      // 都给了：lat/lng 是 BD-09，gcjLat/gcjLng 是 GCJ-02）。字段名与有效性
      // 统一交给 coordOf，取不到有效坐标就跳过，不拿占位值往图上画。
      const ll = coordOf(c);
      if (!ll) continue;
      // passed 三态：true 经过、false 没经过、null 还没生成轨迹（「查围栏/点位」
      // 那条路进来时没有轨迹可比）。把 null 说成「未经过」是错的判断，
      // 用户会以为点位被算法漏掉了。
      const known = c.passed === true || c.passed === false;
      const color = c.passed === true ? tok('--ok') : (c.passed === false ? tok('--danger') : tok('--dim'));
      const state = c.passed === true ? '✓ 轨迹经过'
        : (c.passed === false ? `✗ 未经过（最近 ${c.nearest}m）` : '未生成轨迹，无法判断是否经过');
      group.addLayer(L.circleMarker(ll, {
        radius: 7, color: color, fillColor: color, fillOpacity: 0.85, weight: 2,
        // 没有轨迹时用虚线圈，跟「已判定」的点在图上区分开
        dashArray: known ? null : '3 3',
      }).bindPopup(
        `打卡点 #${c.index}${c.name ? ' ' + esc(c.name) : ''}<br>${state}`
      ));
    }
  }

  // 用户手填的中心点单独标出来。
  //
  // 规划器会往打卡点靠，所以轨迹中心常常离填的坐标有几百米。只画轨迹的话
  // 用户会觉得「坐标没生效」——把锚点也画上，一眼就能看出是「锚点在这、
  // 轨迹在那」，而不是「我的输入被忽略了」。
  const anchor = readLocInputs();
  if (anchor) {
    const ag = toGcj02(anchor.lat, anchor.lng, anchor.coord);
    group.addLayer(L.circleMarker(ag, {
      radius: 9, color: tok('--fg'), fillColor: tok('--fg'), fillOpacity: .18, weight: 3,
    }).bindPopup('你指定的中心点（' + anchor.coord.toUpperCase() + ' 数值）'));
  }

  previewLayer = group.addTo(map);
  try {
    const b = group.getBounds();
    if (b.isValid()) map.fitBounds(b, { padding: [30, 30] });
  } catch (e) {}
}


/* ---------- 账号管理 ---------- */

async function loadAccounts() {
  try {
    const r = await api('/api/accounts');
    renderAccounts(r);
    return r;
  } catch (e) {
    $('accList').innerHTML = `<div class="msg err">${esc(e.message)}</div>`;
  }
}

function renderAccounts(r) {
  $('accCount').textContent = `${r.count} 个 · ${r.ready} 个就绪`;
  const list = $('accList');
  if (!r.accounts || !r.accounts.length) {
    list.innerHTML = '<div class="empty">还没有账号 · 在下面填手机号和密码，点「添加」</div>';
    return;
  }
  list.innerHTML = r.accounts.map(a => {
    const dot = a.loggedIn ? 'var(--ok)' : (a.enabled ? 'var(--warn)' : 'var(--dim)');
    const state = a.loggedIn ? '已登录'
      : (a.hasPassword ? (a.enabled ? '待登录' : '已停用') : '无密码');
    return `<div class="accrow" data-id="${esc(a.id)}" style="display:flex;align-items:center;gap:10px;padding:8px 0;border-bottom:1px solid var(--line-soft)${a.current ? ';background:var(--panel2);border-radius:6px;padding-left:8px' : ''}">
      <span style="width:8px;height:8px;border-radius:50%;background:${dot};flex:none"></span>
      <div class="accname" style="flex:1;min-width:0">
        <b style="font-size:13px">${esc(a.label)}${a.current ? ' <span style="color:var(--accent);font-size:11px">当前</span>' : ''}</b>
        <div class="hint" style="font-size:11px">${esc(a.username)} · ${esc(a.school || '—')} · ${state}</div>
      </div>
      <button class="ghost mini" data-act="switch"  data-id="${esc(a.id)}" ${a.current ? 'disabled' : ''}>切换</button>
      <button class="ghost mini" data-act="login"   data-id="${esc(a.id)}" ${a.hasPassword ? '' : 'disabled'}>重登</button>
      <button class="ghost mini" data-act="logout"  data-id="${esc(a.id)}" ${a.loggedIn ? '' : 'disabled'}>退出</button>
      <button class="ghost mini" data-act="toggle"  data-id="${esc(a.id)}">${a.enabled ? '停用' : '启用'}</button>
      <button class="ghost mini" data-act="del"     data-id="${esc(a.id)}" style="color:var(--danger)">删除</button>
    </div>`;
  }).join('');

  list.querySelectorAll('button[data-act]').forEach(b => {
    b.onclick = () => accountAction(b.dataset.act, b.dataset.id);
  });
}

/* 账号写操作进行中标记：一次请求没结算前，连点其余写按钮直接忽略，
   避免切换/重登/退出/停用/删除并发打到后端。 */
let accActionBusy = false;
async function accountAction(act, id) {
  if (accActionBusy) return;
  accActionBusy = true;
  // 记下每个按钮原本的可用状态：失败或用户取消时按原样恢复，
  // 不能一律恢复成可用（「退出」对未登录账号本来就该是禁用的）。
  const btns = Array.from(document.querySelectorAll('#accList button[data-act]'));
  const prevDisabled = btns.map(b => b.disabled);
  btns.forEach(b => { b.disabled = true; });
  const m = $('accMsg');
  try {
    if (act === 'del') {
      if (!confirm('删除这个账号？\n\n会先退出登录再删（不然服务端会话留活，下次登要锁一小时），存盘的密码也会一起删掉。\n\n只是想换账号的话，用旁边的「退出」——密码留着，随时重登。')) return;
      m.textContent = '退出登录中…';
      const url = '/api/accounts/' + encodeURIComponent(id);
      let r = await api(url, { method: 'DELETE' });
      // 服务端没确认退出时后端不会真删，先让用户知道后果再决定
      if (r.needConfirm) {
        if (!confirm((r.warning || '服务端未确认退出登录。') + '\n\n仍要删除这个账号？')) {
          m.textContent = '已取消删除，账号还在';
          m.className = 'msg';
          return;
        }
        r = await api(url + '?force=1', { method: 'DELETE' });
      }
      m.textContent = r.remoteLogout
        ? '已退出登录并删除'
        : (r.removed ? '已删除（服务端未确认退出，建议半小时内别重登）' : '已取消删除');
    } else if (act === 'switch') {
      await api('/api/accounts/' + encodeURIComponent(id) + '/switch', { method: 'POST' });
      m.textContent = '已切换';
      await boot();
    } else if (act === 'login') {
      m.textContent = '登录中…';
      const r = await api('/api/accounts/' + encodeURIComponent(id) + '/login', { method: 'POST' });
      m.textContent = '登录成功：' + (r.name || r.uid);
    } else if (act === 'logout') {
      // 退出登录：通知服务端让 token 失效，本地只清登录态，密码留着。
      // 不走这一步直接删账号的话，服务端会话还活着，账号仍被标记「已登录」，
      // 下次登录触发 10121 并锁一小时。
      const r = await api('/api/accounts/' + encodeURIComponent(id) + '/logout', { method: 'POST' });
      m.textContent = r.remoteLogout
        ? '已退出登录，密码已保留，随时可以重登'
        : '本地已退出，服务端未确认（半小时内别重登）';
    } else if (act === 'toggle') {
      await api('/api/accounts/' + encodeURIComponent(id) + '/toggle', { method: 'POST' });
      m.textContent = '';
    }
    m.className = 'msg';
    await loadAccounts();
  } catch (e) {
    m.textContent = e.message;
    m.className = 'msg err';
  } finally {
    // 成功路径已经由 loadAccounts() 重渲染出新按钮，这里的旧按钮已脱落，
    // 恢复它们无副作用；失败/取消路径则靠这一步把按钮放回原状态。
    btns.forEach((b, i) => { b.disabled = prevDisabled[i]; });
    accActionBusy = false;
  }
}

/* ---------- 何时跑 ---------- */
$('rWhen').onchange = () => {
  const v = $('rWhen').value;
  $('wrapAt').style.display   = (v === 'at') ? '' : 'none';
  $('wrapDays').style.display = (v === 'at' || v === 'rand') ? '' : 'none';
  $('wrapAgo').style.display  = (v === 'ago') ? '' : 'none';
};

/** 问后端要补跑时刻。返回 {startMs, startText, stopText, clamped} 或 null（现在跑）。 */
async function resolveStartAt() {
  const mode = $('rWhen').value;
  if (mode === 'now') return null;
  const dur = Math.round(parseFloat($('rDur').value) * 60) || 720;
  const qs = new URLSearchParams({ mode, dur: String(dur) });
  if (mode === 'at') {
    qs.set('hhmm', $('rAt').value || '07:30');
    qs.set('days', $('rDays').value || '0');
  } else if (mode === 'ago') {
    qs.set('minutes', $('rAgo').value || '60');
  } else if (mode === 'rand') {
    qs.set('days', $('rDays').value || '0');
  }
  const r = await api('/api/starttimes?' + qs.toString());
  if (r.clamped) {
    if (!confirm(`你选的时间会让结束时刻落在未来。\n\n已自动提前到：${r.startText}\n结束：${r.stopText}\n\n继续？`)) {
      throw new Error('已取消');
    }
  }
  return r;
}

$('accAdd').onclick = async () => {
  const u = $('accUser').value.trim();
  const p = $('accPass').value;
  const m = $('accMsg');
  if (!u || !p) { m.textContent = '手机号和密码都要填'; m.className = 'msg err'; return; }
  const btn = $('accAdd');
  busy(btn, true);
  m.textContent = '登录中（极验本地求解，可能要几秒）…';
  m.className = 'msg';
  try {
    const r = await api('/api/accounts', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ username: u, password: p })
    });
    m.textContent = `已添加：${r.name || r.uid}`;
    $('accUser').value = '';
    $('accPass').value = '';
    await loadAccounts();
    await boot();
  } catch (e) {
    m.textContent = e.message;
    m.className = 'msg err';
  } finally {
    busy(btn, false);
  }
};

$('accLoginAll').onclick = async () => {
  const m = $('accMsg');
  const btn = $('accLoginAll');
  busy(btn, true);
  m.textContent = '批量登录中…';
  m.className = 'msg';
  try {
    const r = await api('/api/accounts/login-all', { method: 'POST' });
    m.textContent = `完成：${r.ok}/${r.total} 个成功`;
    const bad = (r.results || []).filter(x => !x.ok);
    if (bad.length) {
      m.textContent += ' · 失败：' + bad.map(x => x.error).slice(0, 3).join('；');
      m.className = 'msg warn';
    }
    await loadAccounts();
  } catch (e) {
    m.textContent = e.message;
    m.className = 'msg err';
  } finally {
    busy(btn, false);
  }
};

$('accBatch').onclick = async () => {
  const dist = parseFloat($('rDist').value);
  const dur = readDur(dist);
  const mode = parseInt($('rRunMode').value, 10) || 1;
  const modeName = {1: '记分跑', 4: '户外跑'}[mode] || '记分跑';
  if (!(dist > 0) || !(dur > 0)) { $('accMsg').textContent = '先在上面的表单填好距离和时长'; return; }
  let st = null;
  try { st = await resolveStartAt(); } catch (e) { if (e.message !== '已取消') return; }
  const when = st ? `${st.startText} ~ ${st.stopText}` : '现在开始';
  if (!confirm(`所有已登录账号都跑 ${dist} km / ${dur} 分钟（${modeName}）？\n时间：${when}\n\n账号之间间隔 8 秒，避免同 IP 高频。`)) return;

  const m = $('accMsg');
  const btn = $('accBatch');
  busy(btn, true);
  m.textContent = '批量提交中，别关页面…';
  m.className = 'msg';
  try {
    const r = await api('/api/batch', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        distance: dist, duration: dur,
        runMode: mode === 1 ? 1 : 2,
        // 跑法选什么就发什么：1 记分跑 / 4 户外跑（自由跑，实测同一类）。
        sportType: mode, gapMs: 8000,
        ...altBody(),
        // 批量跑同样要带中心点：不带的话后端只能用默认兜底坐标（成都），
        // 外地的打卡点会围出一个上千公里的闭环（#85）。
        ...locBody(),
        startAtMs: (st ? st.startMs : undefined)
      })
    });
    const lines = (r.results || []).map(x => {
      if (x.ok && x.submitted) return `✓ ${esc(x.id)} → 记录 #${esc(x.recordId)}`;
      if (x.ok) return `· ${esc(x.id)} 未提交`;
      return `✗ ${esc(x.id)} → ${esc(x.error)}`;
    });
    m.innerHTML = `<b>完成：${r.submitted}/${r.total} 个已提交</b><pre class="mono" style="font-size:11px;white-space:pre-wrap;max-height:240px;overflow:auto;margin-top:6px">${lines.join('\n')}</pre>`;
    m.className = r.submitted === r.total ? 'msg ok' : 'msg warn';
    await loadAccounts();
  } catch (e) {
    m.textContent = e.message;
    m.className = 'msg err';
  } finally {
    busy(btn, false);
  }
};


;
/* 地图初始化、校区定位、选点与坐标系换算。加载顺序约束见 js/core.js 头注释。 */
/* ---------- 地图 ---------- */
let map, layer, marker, previewLayer;
function initMap() {
  if (map) return;
  // 和 App 用同一套底图：App 里就是高德（DEX 里 com/amap/api/ 2564 处、
  // autonavi 600 处，com/baidu/mapapi/ 是空的）。
  //
  // 关键：高德瓦片是按 GCJ-02 网格切的，Leaflet 会把传进去的经纬度直接
  // 当作瓦片坐标算 z/x/y。所以喂给 Leaflet 的必须是 GCJ-02——点位用
  // gcjLat/gcjLng，手绘出来的也是 GCJ-02，不能混用 BD-09。
  // 初始视野不能钉死任何一所学校。这里原来写的是开发时那所校区的坐标，
  // 别人一打开就看到自己没去过的城市。先给全国范围，登录后由
  // fitToAccountArea() 按真实围栏自动缩到本校。
  map = L.map('map', { zoomControl: true }).setView([34.5, 108.9], 4);

  const roadMap = L.tileLayer(
    'https://webrd0{s}.is.autonavi.com/appmaptile?lang=zh_cn&size=1&scale=1&style=8&x={x}&y={y}&z={z}',
    { subdomains: '1234', maxZoom: 18, attribution: '© 高德地图' }
  );
  const satellite = L.tileLayer(
    'https://webst0{s}.is.autonavi.com/appmaptile?style=6&x={x}&y={y}&z={z}',
    { subdomains: '1234', maxZoom: 18, attribution: '© 高德地图' }
  );
  // 卫星图叠加路网标注，看着更像 App
  const satelliteLabel = L.tileLayer(
    'https://webst0{s}.is.autonavi.com/appmaptile?style=8&x={x}&y={y}&z={z}',
    { subdomains: '1234', maxZoom: 18 }
  );
  const satLayer = L.layerGroup([satellite, satelliteLabel]);

  roadMap.addTo(map);
  L.control.layers({ '高德路网': roadMap, '高德卫星': satLayer }, null,
    { position: 'topright' }).addTo(map);
  layer = L.layerGroup();
  if (!$('showRec') || $('showRec').checked) layer.addTo(map);
  initDrawing();
  initBlockers();
  // 定位控件单独初始化：原先挂在 initDrawing 末尾，而 initDrawing 开头有
  // `map.__drawBound` 守卫，一旦地图被重复初始化就再也不执行，「定位」按钮
  // 的点击处理器根本没绑上，点了毫无反应。
  initLoc();
  fitToAccountArea();
}

// 把视野挪到当前账号真实所在的校区。
//
// 没有围栏的学校（issue #2 那种 geoFences=null）拿不到边界，这时保持全国
// 视图不动——宁可不缩放，也不要猜一个坐标。
/// 围栏中心（BD-09 的多边形 → 简单平均）。
function fenceCenter(f) {
  const ring = Array.isArray(f && f.ring) ? f.ring : [];
  if (!ring.length) return null;
  let la = 0, ln = 0;
  for (const p of ring) {
    const a = Array.isArray(p) ? p[0] : p && p[0];
    const b = Array.isArray(p) ? p[1] : p && p[1];
    if (!Number.isFinite(a) || !Number.isFinite(b)) continue;
    la += a; ln += b;
  }
  return [la / ring.length, ln / ring.length];
}

/// 把账号下发的围栏填进「校区/场地」下拉。
///
/// 一个学校有多个校区时服务端会下发多个围栏，但界面原来只把它们并成一个
/// 视野框（fitBounds），没有任何地方能选——用户看到的可用场地就只有锚点
/// 碰巧落在的那一个。这里列出来，选中就把锚点挪过去，让
/// `fence::select_by_anchor` 真的换到那个校区。
function fillFenceSelect(fences) {
  const sel = $('fenceSel');
  if (!sel) return;
  const cur = sel.value;
  sel.innerHTML = '<option value="">校区/场地（先查一次）</option>';
  fences.forEach((f, i) => {
    const o = document.createElement('option');
    o.value = String(i);
    const nm = (f.name || '').trim();
    o.textContent = nm ? `${i + 1}. ${nm}` : `${i + 1}. ${Math.round((f.ring || []).length)} 点多边形`;
    sel.appendChild(o);
  });
  // 只有一个场地时不打扰，直接选中
  if (fences.length === 1) sel.value = '0';
  else if (cur && sel.querySelector(`option[value="${cur}"]`)) sel.value = cur;
  sel.dataset.count = String(fences.length);
  window.__fences = fences;
  if (fences.length > 1) {
    $('llInfo').textContent = `账号下有 ${fences.length} 个校区/场地，可在左上角切换`;
  }
}

async function fitToAccountArea() {
  try {
    const r = await api('/api/fences');
    const fences = r.fences || [];
    fillFenceSelect(fences);
    if (!fences.length || !map) return;
    const g = L.featureGroup();
    let added = 0;
    for (const f of fences) {
      const ring = fenceRing(f);
      if (ring.length < 3) continue;
      g.addLayer(L.polygon(ring, { opacity: 0, fillOpacity: 0 }));
      added++;
    }
    if (!added) return;
    const b = g.getBounds();
    if (b.isValid()) map.fitBounds(b, { padding: [40, 40] });
  } catch (e) {
    // 没登录或接口异常都走这里，保持全国视图即可
  }
}


/* 选了校区/场地：把定位锚点挪到该围栏中心。
 *
 * 锚点决定 `fence::select_by_anchor` 选哪个围栏——所以这一步等效于
 * 「换到那个校区的田径场」。围栏是 BD-09，填给输入框要转成 GCJ-02
 * （底图是高德），否则又会偏几百米。 */
document.addEventListener('change', (e) => {
  if (!e.target || e.target.id !== 'fenceSel') return;
  const idx = e.target.value;
  if (idx === '') return;
  const f = (window.__fences || [])[Number(idx)];
  const c = f && fenceCenter(f);
  if (!c) return;
  const bd2gcj = (la, ln) => {
    // 和后端 bd09_to_gcj02 同一套参数（BD09 → GCJ02 的反算）
    const x = ln - 0.0065, y = la - 0.006;
    const z = Math.sqrt(x * x + y * y) - 0.00002 * Math.sin(y * Math.PI * 3000 / 180);
    const t = Math.atan2(y, x) - 0.000003 * Math.cos(x * Math.PI * 3000 / 180);
    return [z * Math.sin(t), z * Math.cos(t)];
  };
  const [gl, go] = bd2gcj(c[0], c[1]);
  setPickLocation(gl, go, false);
  $('llCoord').value = 'gcj02';
  $('llInfo').textContent = `已切到「${(f.name || '场地 ' + (Number(idx) + 1)).trim()}」`;
  if (map && Number.isFinite(gl) && Number.isFinite(go)) {
    map.setView([gl, go], Math.max(map.getZoom(), 16));
  }
});

/* ---------- 校区定位（围栏拿不到时手动指定） ----------
 * 服务端围栏接口对部分学校是空的，没有中心点就规划不了。这里让人自己
 * 说校门在哪儿：手输，或者直接在地图上点一下。
 *
 * 这一带的底图是高德瓦片，Leaflet 的 latlng 数值就是 GCJ-02，所以点选
 * 出来的坐标标成 GCJ-02，交给后端统一转 BD-09。
 */
let pickMode = false;
let locMarker = null;

function readLocInputs() {
  const lat = parseFloat($('llLat').value);
  const lng = parseFloat($('llLng').value);
  if (!Number.isFinite(lat) || !Number.isFinite(lng)) return null;
  if (lat < -90 || lat > 90 || lng < -180 || lng > 180) return null;
  // -1 / 0 是占位哨兵（和点位解析同一套规则），填进来等于没填
  if (isPlaceholderCoord(lat) || isPlaceholderCoord(lng)) return null;
  return { lat: lat, lng: lng, coord: $('llCoord').value };
}

// 终点：留空 = 保持原来的闭环（跑完回起点）；填了 = 收在这里。
// 服务端要 BD-09，前端输入是底图坐标（GCJ-02），转换在后端做（与锚点同一套）。
let endPickMode = false;
let endMarker = null;
function readEndInputs() {
  const lat = parseFloat($('endLat').value);
  const lng = parseFloat($('endLng').value);
  if (!Number.isFinite(lat) || !Number.isFinite(lng)) return null;
  if (lat < -90 || lat > 90 || lng < -180 || lng > 180) return null;
  if (isPlaceholderCoord(lat) || isPlaceholderCoord(lng)) return null;
  return { lat: lat, lng: lng };
}
function endBody() {
  const v = readEndInputs();
  return v ? { endLat: v.lat, endLng: v.lng } : {};
}
function drawEndMarker() {
  if (!map) return;
  if (endMarker) { map.removeLayer(endMarker); endMarker = null; }
  const v = readEndInputs();
  if (!v) { $('endInfo').textContent = '留空时跑完绕回起点'; return; }
  endMarker = L.circleMarker([v.lat, v.lng], {
    radius: 7, color: tok('--danger'), fillColor: tok('--danger'), fillOpacity: .85, weight: 2,
  }).addTo(map).bindTooltip('终点');
  $('endInfo').textContent = '终点已设：跑完收在这里';
}
function setEndPickMode(on) {
  endPickMode = !!on;
  $('endPick').textContent = endPickMode ? '点地图上的终点…' : '在地图上点终点';
  if (map) map.getContainer().style.cursor = (endPickMode || pickMode) ? 'crosshair' : '';
  if (endPickMode && drawMode) setDrawMode(false);
  if (endPickMode && pickMode) setPickMode(false);
  if (endPickMode && blockMode) setBlockMode(false);
}

// 只把有值的字段塞进请求体；留空时后端照旧走围栏
function locBody() {
  const v = readLocInputs();
  return v ? { lat: v.lat, lng: v.lng, coord: v.coord } : {};
}

function setPickMode(on) {
  pickMode = !!on;
  $('llPick').textContent = pickMode ? '点地图上的位置…' : '在地图上点选';
  if (map) map.getContainer().style.cursor = pickMode ? 'crosshair' : '';
  // 和手绘、禁区互斥：一次点击不能被两个模式抢
  if (pickMode && drawMode) setDrawMode(false);
  if (pickMode && blockMode) setBlockMode(false);
}

function setPickLocation(lat, lng, fromMap) {
  $('llLat').value = lat.toFixed(6);
  $('llLng').value = lng.toFixed(6);
  if (fromMap) $('llCoord').value = 'gcj02';
  if (map) {
    if (locMarker) map.removeLayer(locMarker);
    // 用十字 + 常显标签，**不要**再用圆圈：打卡点是圆圈（绿/红/灰），
    // 锚点也画圆圈的话，用户会把橙色的那个数成「第 5 个打卡点」。
    locMarker = L.marker([lat, lng], {
      icon: L.divIcon({
        className: 'anchor-icon',
        html: '<div class="anchor-cross"></div><div class="anchor-label">校区中心</div>',
        iconSize: [64, 40], iconAnchor: [32, 20],
      }),
      keyboard: false,
    }).addTo(map);
  }
  $('llInfo').textContent = fromMap ? '已取到地图点（GCJ-02），提交时自动换算' : '';
}

function clearLoc() {
  $('llLat').value = '';
  $('llLng').value = '';
  if (locMarker && map) { map.removeLayer(locMarker); locMarker = null; }
  $('llInfo').textContent = '已清空，改回用围栏中心';
}

// 把输入框里的坐标同步到地图：画标记 + 把视野移过去。
// 少了这一步，用户填完坐标看地图还是原来那片区域，会以为没生效。
/* ---------- 坐标系换算（与 api/coord.rs 同一套公式） ----------
 * 地图用的是高德瓦片，Leaflet 的 latlng 必须按 GCJ-02 网格解释。用户在
 * 下拉里选百度（BD-09）或 GPS 原始（WGS-84）时，直接把数字丢给 setView
 * 会跳到偏几百米的地方——看着像「没跳到我说的地方」。所以先换算再定位。
 */
const COORD_PI = Math.PI;
const COORD_A = 6378245.0;
const COORD_EE = 0.00669342162296594323;
const COORD_X_PI = Math.PI * 3000.0 / 180.0;

function _outOfChina(lat, lng) {
  return lng < 72.004 || lng > 137.8347 || lat < 0.8293 || lat > 55.8271;
}
function _tLat(x, y) {
  let r = -100.0 + 2.0 * x + 3.0 * y + 0.2 * y * y + 0.1 * x * y + 0.2 * Math.sqrt(Math.abs(x));
  r += (20.0 * Math.sin(6.0 * x * COORD_PI) + 20.0 * Math.sin(2.0 * x * COORD_PI)) * 2.0 / 3.0;
  r += (20.0 * Math.sin(y * COORD_PI) + 40.0 * Math.sin(y / 3.0 * COORD_PI)) * 2.0 / 3.0;
  r += (160.0 * Math.sin(y / 12.0 * COORD_PI) + 320 * Math.sin(y * COORD_PI / 30.0)) * 2.0 / 3.0;
  return r;
}
function _tLng(x, y) {
  let r = 300.0 + x + 2.0 * y + 0.1 * x * x + 0.1 * x * y + 0.1 * Math.sqrt(Math.abs(x));
  r += (20.0 * Math.sin(6.0 * x * COORD_PI) + 20.0 * Math.sin(2.0 * x * COORD_PI)) * 2.0 / 3.0;
  r += (20.0 * Math.sin(x * COORD_PI) + 40.0 * Math.sin(x / 3.0 * COORD_PI)) * 2.0 / 3.0;
  r += (150.0 * Math.sin(x / 12.0 * COORD_PI) + 300.0 * Math.sin(x / 30.0 * COORD_PI)) * 2.0 / 3.0;
  return r;
}
function wgs84ToGcj02(lat, lng) {
  if (_outOfChina(lat, lng)) return [lat, lng];
  let dLat = _tLat(lng - 105.0, lat - 35.0);
  let dLng = _tLng(lng - 105.0, lat - 35.0);
  const radLat = lat / 180.0 * COORD_PI;
  let magic = Math.sin(radLat);
  magic = 1 - COORD_EE * magic * magic;
  const sqrtMagic = Math.sqrt(magic);
  dLat = (dLat * 180.0) / ((COORD_A * (1 - COORD_EE)) / (magic * sqrtMagic) * COORD_PI);
  dLng = (dLng * 180.0) / (COORD_A / sqrtMagic * Math.cos(radLat) * COORD_PI);
  return [lat + dLat, lng + dLng];
}
function gcj02ToBd09(lat, lng) {
  const z = Math.sqrt(lng * lng + lat * lat) + 0.00002 * Math.sin(lat * COORD_X_PI);
  const t = Math.atan2(lat, lng) + 0.000003 * Math.cos(lng * COORD_X_PI);
  return [z * Math.sin(t) + 0.006, z * Math.cos(t) + 0.0065];
}
function bd09ToGcj02(lat, lng) {
  const x = lng - 0.0065, y = lat - 0.006;
  const z = Math.sqrt(x * x + y * y) - 0.00002 * Math.sin(y * COORD_X_PI);
  const t = Math.atan2(y, x) - 0.000003 * Math.cos(x * COORD_X_PI);
  return [z * Math.sin(t), z * Math.cos(t)];
}

// 任意坐标系 → GCJ-02（地图能直接定位的那套）
function toGcj02(lat, lng, sys) {
  if (sys === 'bd09') return bd09ToGcj02(lat, lng);
  if (sys === 'wgs84') return wgs84ToGcj02(lat, lng);
  return [lat, lng];
}

function syncLocToMap() {
  if (!map) return;
  const v = readLocInputs();
  if (!v) {
    if (locMarker) { map.removeLayer(locMarker); locMarker = null; }
    $('llInfo').textContent = '';
    return;
  }
  // 换算到 GCJ-02 再定位：地图是高德瓦片，数值必须按 GCJ-02 解释
  try {
    const g = toGcj02(v.lat, v.lng, v.coord);
    if (locMarker) map.removeLayer(locMarker);
    locMarker = L.marker(g, {
      icon: L.divIcon({
        className: 'anchor-icon',
        html: '<div class="anchor-cross"></div><div class="anchor-label">校区中心</div>',
        iconSize: [64, 40], iconAnchor: [32, 20],
      }),
      keyboard: false,
    }).addTo(map);
    // 容器显示出来之前尺寸是 0，setView 会算错中心，先让它重新量一次
    map.invalidateSize();
    // 已经放大得比 15 级更近就别缩回去，避免每次都把手动缩放重置
    const z = Math.max(map.getZoom() || 15, 15);
    map.setView(g, z);
    $('llInfo').textContent = v.coord === 'gcj02'
      ? '已定位到 ' + g[0].toFixed(5) + ', ' + g[1].toFixed(5)
      : '已定位到 ' + g[0].toFixed(5) + ', ' + g[1].toFixed(5) +
        '（' + v.coord.toUpperCase() + ' 已换算到高德底图）';
  } catch (e) {
    $('llInfo').textContent = '定位失败：' + e.message;
  }
}

let locSyncTimer = null;

/// 查围栏 + 必到点（不生成轨迹）。
///
/// 锚点用「纬度/经度」里填的值（按「坐标来自」换算成 GCJ-02 传给后端），
/// 留空就让后端取围栏质心。
async function fetchFencesAndPoints() {
  const info = $('llInfo');
  const btn = $('llFetch');
  if (btn) { btn.disabled = true; btn.textContent = '查询中…'; }
  if (info) info.textContent = '正在拉围栏与点位…';
  try {
    const a = readLocInputs();
    const qs = new URLSearchParams();
    if (a) {
      const g = toGcj02(a.lat, a.lng, a.coord);
      qs.set('lat', g[0].toFixed(6));
      qs.set('lng', g[1].toFixed(6));
    }
    const d = $('rDist') ? $('rDist').value : '';
    if (d) qs.set('distance', String(d));
    const r = await api('/api/points?' + qs.toString());
    const points = (r.points || []).map(p => ({
      index: p.index,
      gcjLat: p.gcjLat,
      gcjLng: p.gcjLng,
      name: p.name,
      // 没跑轨迹，过没过不知道就别说「未经过」
      passed: null,
      nearest: null,
    }));
    drawPreview(null, r.fence, points);
    const bits = [];
    bits.push(r.fence && fenceRing(r.fence).length >= 3
      ? `围栏「${r.fence.name || r.fence.id}」`
      : '未取到围栏');
    // 说清楚「那一圈颜色是什么」，否则用户会把橙色的校区中心数成第 5 个点
    bits.push(`${points.length} 个必到点（灰虚线＝还没跑，不知道过没过）`);
    bits.push('橙十字＝校区中心');
    if (r.anchorFrom) bits.push('锚点：' + r.anchorFrom);
    if (info) info.textContent = bits.join(' · ');
    if (!points.length) {
      setOut('查到了围栏但服务端没下发必到点。这种校区（issue #2 那类）没有点位，只能手绘或让算法按围栏自由规划。');
    }
  } catch (e) {
    if (info) info.textContent = '查询失败：' + e.message;
  } finally {
    if (btn) { btn.disabled = false; btn.textContent = '查围栏/点位'; }
  }
}

function initLoc() {
  if (!map || map.__locBound) return;
  map.__locBound = true;

  // 明确的「定位」：填完数字点一下，地图立刻跳过去。
  // 防抖那套是打字时顺手跟着动，但用户要的是一个确定的动作，
  // 点下去必须立刻有反应，不能等 500 毫秒。
  $('llGo').onclick = () => {
    const v = readLocInputs();
    if (!v) {
      $('llInfo').textContent = '纬度和经度都要填，范围别越界';
      return;
    }
    syncLocToMap();
  };
  $('llPick').onclick = () => setPickMode(!pickMode);
  $('endPick').onclick = () => setEndPickMode(!endPickMode);
  $('endClear').onclick = () => {
    $('endLat').value = '';
    $('endLng').value = '';
    drawEndMarker();
  };
  ['endLat', 'endLng'].forEach(id => { $(id).onchange = drawEndMarker; });
  $('llClear').onclick = clearLoc;

  // 打字过程中不要每敲一位就跳一次地图，停下来再同步
  ['llLat', 'llLng'].forEach(id => {
    $(id).oninput = () => {
      $('llInfo').textContent = '';
      clearTimeout(locSyncTimer);
      locSyncTimer = setTimeout(syncLocToMap, 500);
    };
    // 回车等同点「定位」，输完直接敲回车最顺手
    $(id).onkeydown = ev => {
      if (ev.key === 'Enter') {
        ev.preventDefault();
        clearTimeout(locSyncTimer);
        $('llGo').click();
      }
    };
  });
  $('llCoord').onchange = () => syncLocToMap();

  // 点选改走 Leaflet 的 click：它自己区分了「拖动地图」和「点一下」，
  // 比在 pointerdown 上抢事件可靠——拖动结束时的 pointerdown 会被误判成点选。
  map.on('click', ev => {
    if (endPickMode) {
      const ll = ev.latlng;
      $('endLat').value = ll.lat.toFixed(6);
      $('endLng').value = ll.lng.toFixed(6);
      setEndPickMode(false);
      drawEndMarker();
      return;
    }
    if (!pickMode) return;
    setPickLocation(ev.latlng.lat, ev.latlng.lng, true);
    setPickMode(false);
  });

  // 绑定成功留个可见痕迹：看不到这句说明控件没初始化，别去猜别的原因
  const info = $('llInfo');
  // 只查围栏 + 必到点，不生成轨迹。
  //
  // 这按钮存在的理由：围栏和点位以前只出现在 /api/plan 的响应里，所以想
  // 看见自己学校的电子围栏，必须先画一条线、跑完一次规划——issue #3 里
  // 「得先在手绘图上生成轨迹之后才能看到点位」就是这件事。查询本身是只读
  // GET，不该绑在规划上。
  const fetchBtn = $('llFetch');
  if (fetchBtn && !fetchBtn.__bound) {
    fetchBtn.__bound = true;
    fetchBtn.addEventListener('click', fetchFencesAndPoints);
  }

  const ncBtn = $('netcheckBtn');
  if (ncBtn && !ncBtn.__bound) {
    ncBtn.__bound = true;
    ncBtn.addEventListener('click', runNetcheck);
  }

  if (info && !info.textContent) info.textContent = '填经纬度后点「定位」';
}

/* 网络自检：生成卡住时先点这个，确认是 Overpass 还是瓦片那条链路不通 */
async function runNetcheck() {
  const btn = $('netcheckBtn'), out = $('ncOut');
  busy(btn, true);
  out.style.display = 'block';
  out.textContent = '检测中…（Overpass 每项最多 8 秒，瓦片 6 秒）';
  try {
    const d = await api('/api/netcheck', { cache: 'no-store' });
    const lines = (d.items || []).map(it =>
      `${it.ok ? '✓' : '✗'} ${it.name}  ${it.ms}ms${it.ok ? '' : '  ' + (it.detail || '')}`);
    lines.push('');
    lines.push(d.hint || '');
    lines.push(`版本 ${d.version || '未知'}`);
    out.textContent = lines.join('\n');
  } catch (e) {
    out.textContent = '自检失败：' + ((e && e.message) || e);
  } finally {
    busy(btn, false);
  }
}


;
/* 手绘围栏与禁区标注。加载顺序约束见 js/core.js 头注释。 */
/* ---------- 手绘轨迹 ---------- */

// 手绘状态。strokes 是若干条独立笔画，用户可能分几次画完整个圈。
let drawMode = false;
let strokes = [];
let currentStroke = null;
let drawLayer = null;
let isPointerDown = false;

// 两点间距离（米），haversine。前端只用它显示里程，精度够。
function metersBetween(a, b) {
  const R = 6371000;
  const rad = d => d * Math.PI / 180;
  const dLat = rad(b[0] - a[0]);
  const dLng = rad(b[1] - a[1]);
  const x = dLng * Math.cos(rad((a[0] + b[0]) / 2));
  return R * Math.sqrt(x * x + dLat * dLat);
}
// 橡皮：按住划过的地方，删掉半径内的手绘点。
//
// 手绘最常见的修正是「某一段画歪了 / 穿进楼里了」。整笔撤销太粗（一笔就是
// 半圈），清空重画更亏。这里只删局部点，删断的地方按段拆成独立笔画，
// 用户补一笔接回去即可。
let eraseMode = false;
let isErasing = false;
const ERASE_RADIUS_M = 12;

function eraseAt(lat, lng) {
  let touched = false;
  for (let si = strokes.length - 1; si >= 0; si--) {
    const st = strokes[si];
    const pieces = [];
    let seg = [];
    for (const q of st) {
      if (metersBetween(q, [lat, lng]) <= ERASE_RADIUS_M) {
        touched = true;
        if (seg.length >= 2) pieces.push(seg);
        seg = [];
      } else {
        seg.push(q);
      }
    }
    if (seg.length >= 2) pieces.push(seg);
    // 没改动就别动这一笔（pieces 会等于原笔，但对象不同，比较段数+首尾更稳）
    if (!(pieces.length === 1 && pieces[0].length === st.length)) {
      strokes.splice(si, 1, ...pieces);
    }
  }
  if (touched) redrawStrokes();
}

function strokesLength() {
  let m = 0;
  for (const st of strokes) {
    for (let i = 1; i < st.length; i++) m += metersBetween(st[i - 1], st[i]);
  }
  return m;
}
function redrawStrokes() {
  if (!map) return;
  if (drawLayer) map.removeLayer(drawLayer);
  drawLayer = L.featureGroup().addTo(map);
  for (const st of strokes) {
    L.polyline(st, { color: tok('--accent'), weight: 4, opacity: 0.95 }).addTo(drawLayer);
    // 起点单独标一下，用户要知道从哪开跑
    L.circleMarker(st[0], {
      radius: 5, color: tok('--warn'), fillColor: tok('--warn'), fillOpacity: 0.9, weight: 2
    }).addTo(drawLayer).bindTooltip('起点');
  }
  const m = strokesLength();
  let txt = strokes.length
    ? `${strokes.length} 笔 · ${(m / 1000).toFixed(2)} km`
    : '还没画';

  // 记分跑要求顺序经过全部打卡点，画的时候就告诉用户漏了哪个
  if (strokes.length && lastCheckpoints.length) {
    const flat = [];
    for (const st of strokes) flat.push(...st);
    let hit = 0;
    const missed = [];
    for (const c of lastCheckpoints) {
      // 手绘点是 Leaflet 给的 GCJ-02，这里也必须拿打卡点的 GCJ-02 来算距离。
      // 原来写的是 [c.lat, c.lng]（BD-09），两套坐标系混算，500 米上下的偏差
      // 会让「经过/漏掉」判反。坐标拿不到的按「漏掉」计，分母保持一致。
      const ll = coordOf(c);
      if (!ll) { missed.push(`#${c.index}`); continue; }
      let best = Infinity;
      // 点位到任一采样点的距离；采样点本身就够密（3 m 一个）
      for (const q of flat) {
        const d = metersBetween(ll, q);
        if (d < best) best = d;
      }
      if (best < 25) hit++;
      else missed.push(`#${c.index}`);
    }
    txt += ` · 点位 ${hit}/${lastCheckpoints.length}`;
    if (missed.length) txt += `（漏 ${missed.join(',')}）`;
  }
  // 目标里程 vs 实际画了多长 —— 后端只会往日志写一句，界面上看不见。
  // 画短了照样能提交，但成绩按实际里程算，等于白画；这里当场告诉用户差多少。
  if (strokes.length) {
    const targetKm = parseFloat($('rDist') && $('rDist').value);
    const drawnKm = m / 1000;
    if (Number.isFinite(targetKm) && targetKm > 0) {
      const diff = targetKm - drawnKm;
      if (diff > targetKm * 0.1) {
        txt += ` · 目标 ${targetKm.toFixed(2)} km，还差 ${(diff * 1000).toFixed(0)} m`;
      } else if (diff < -targetKm * 0.3) {
        // 画多了不会报错，但成绩只看实际里程，多出来的白跑
        txt += ` · 比目标多 ${(-diff * 1000).toFixed(0)} m（成绩按 ${drawnKm.toFixed(2)} km 算）`;
      } else {
        txt += ` · 目标 ${targetKm.toFixed(2)} km ✓`;
      }
    }
    // 首尾没接上：后端只在 1~120m 之间自动补一段，超了就不补，
    // 提交时会被判「相邻点跳变」。这条比里程差更要紧，必须当场说。
    const flatAll = [];
    for (const st of strokes) flatAll.push(...st);
    if (flatAll.length >= 2) {
      const gap = metersBetween(flatAll[0], flatAll[flatAll.length - 1]);
      if (gap > 120) {
        txt += ` · ⚠ 起点和终点差 ${gap.toFixed(0)} m，超过 120 m 不会自动接上，`;
        txt += `提交会被判跳变，建议补一笔接回去`;
      }
    }
  }
  $('drawInfo').textContent = txt;
}

function setDrawMode(on) {
  drawMode = on;
  if (!map) return;
  if (on) {
    map.dragging.disable();
    map.getContainer().style.cursor = 'crosshair';
    $('drawStart').textContent = '绘制中…';
  } else {
    map.dragging.enable();
    map.getContainer().style.cursor = '';
    $('drawStart').textContent = '继续绘制';
  }
}
function clearDrawing() {
  strokes = [];
  currentStroke = null;
  isPointerDown = false;
  redrawStrokes();
}
function useDrawing() {
  const usable = strokes.filter(s => s.length >= 2);
  if (!usable.length) { alert('先画一条线'); return null; }
  // 多笔按顺序首尾拼成一条，供后端重采样
  const merged = [];
  for (const st of usable) {
    if (merged.length && metersBetween(merged[merged.length - 1], st[0]) < 30) {
      merged.push(...st.slice(1));
    } else {
      merged.push(...st);
    }
  }
  return merged;
}

/* ---------- 禁区标注 ----------
 * OSM 在国内校园基本是空白（实测这个校区整个 bbox 只有 15 个 way、76 个
 * node，一栋楼都没有），Overpass 拉不到建筑轮廓，轨迹就只能按几何直线走，
 * 从教学楼、宿舍楼中间穿过去。
 *
 * 这里让人在地图上圈一次：拖出矩形盖住楼，存到本地 blockers.json，
 * 之后所有规划都会绕开（fence_route::avoid_blockers）。
 */
let blockMode = false, blockStart = null, blockTemp = null, localBlockers = [];
let blockLayer = null;

function blockerRectFromBounds(b) {
  return [
    [b.getSouth(), b.getWest()],
    [b.getSouth(), b.getEast()],
    [b.getNorth(), b.getEast()],
    [b.getNorth(), b.getWest()],
  ];
}

function drawBlockers() {
  if (!blockLayer) return;
  blockLayer.clearLayers();
  localBlockers.forEach(poly => {
    L.polygon(poly, { color: tok('--bad'), weight: 2, dashArray: '5 3', fillOpacity: .18 })
      .addTo(blockLayer);
  });
  const n = localBlockers.length;
  $('blockInfo').textContent = blockMode
    ? (n ? `拖拽继续圈，共 ${n} 块；画完点「保存禁区」` : '在地图上按住拖出一个矩形，把楼盖住')
    : (n ? `已标注 ${n} 块禁区（轨迹会绕开）` : '还没标注禁区');
}

function setBlockMode(v) {
  blockMode = v;
  $('blockStart').textContent = v ? '停止标注' : '标注禁区（画楼）';
  if (map) map.getContainer().style.cursor = v ? 'crosshair' : '';
  if (!v && blockTemp) { blockTemp.remove(); blockTemp = null; }
  blockStart = null;
  drawBlockers();
}

async function loadBlockers() {
  try {
    const r = await api('/api/blockers');
    localBlockers = (r.polys || []).map(p => p.map(q => [q[0], q[1]]));
    drawBlockers();
  } catch (e) {
    $('blockInfo').textContent = '读取已存禁区失败：' + e.message;
  }
}

function initBlockers() {
  if (!map || map.__blockBound) return;
  map.__blockBound = true;
  blockLayer = L.layerGroup().addTo(map);
  $('blockStart').onclick = () => setBlockMode(!blockMode);
  $('blockUndo').onclick = () => {
    if (!localBlockers.length) return;
    localBlockers.pop();
    drawBlockers();
  };
  $('blockSave').onclick = async () => {
    const btn = $('blockSave');
    if (btn.disabled) return;
    // 打卡点回钉会撤销避让（`pin_checkpoints` 无条件把点插回路径），所以
    // 一块盖住打卡点的禁区等于对那个点无效——绕出去又被钉回来。审计链是
    // 「先推再钉」三步互相打架，更彻底的做法是路图求解时就把必经点当输入，
    // 做不到就直接报错，不留静默穿墙。
    // 这里至少在保存那一刻就把话说清楚，别等生成完才发现墙上有个洞。
    if (lastCheckpoints.length && localBlockers.length) {
      const covered = [];
      lastCheckpoints.forEach((c, i) => {
        const ll = coordOf(c);
        if (!ll) return;
        if (localBlockers.some(poly => pointInPoly(poly, ll[0], ll[1]))) {
          const name = (c.pointName || c.name || '').trim();
          covered.push(name ? `#${i + 1} ${name}` : `#${i + 1}`);
        }
      });
      if (covered.length && !confirm(
        `${covered.length} 个打卡点落在你要保存的禁区里：\n\n${covered.join('\n')}\n\n` +
        `这些点必须经过（服务端按轨迹是否到过点位判定），而绕行会被打卡点回钉撤销——` +
        `所以这几块禁区对它们无效，轨迹仍会穿过去。\n\n` +
        `想真正绕开就把禁区缩小、或者挪开不要压住打卡点。\n\n仍然保存？`
      )) return;
    }
    busy(btn, true);
    try {
      const r = await api('/api/blockers', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ polys: localBlockers }),
      });
      $('blockInfo').textContent = `已保存 ${r.saved} 块禁区，之后的轨迹会绕开`;
      setBlockMode(false);
    } catch (e) {
      $('blockInfo').textContent = '保存失败：' + e.message;
    } finally {
      busy(btn, false);
    }
  };
  loadBlockers();
}

function initDrawing() {
  if (!map || map.__drawBound) return;
  map.__drawBound = true;
  const el = map.getContainer();

  const toLatLng = ev => {
    const r = el.getBoundingClientRect();
    return map.containerPointToLatLng(L.point(ev.clientX - r.left, ev.clientY - r.top));
  };

  el.addEventListener('pointerdown', ev => {
    if (blockMode) {
      ev.preventDefault();
      blockStart = toLatLng(ev);
      blockTemp = L.rectangle(L.latLngBounds(blockStart, blockStart), {
        color: '#f85149', weight: 2, fillOpacity: .2,
      }).addTo(map);
      return;
    }
    if (!drawMode) return;
    if (eraseMode) {
      ev.preventDefault();
      isErasing = true;
      try { el.setPointerCapture(ev.pointerId); } catch (e) {}
      const p = toLatLng(ev);
      eraseAt(p.lat, p.lng);
      return;
    }
    ev.preventDefault();
    isPointerDown = true;
    el.setPointerCapture(ev.pointerId);
    const ll = toLatLng(ev);
    currentStroke = [[ll.lat, ll.lng]];
    strokes.push(currentStroke);
    redrawStrokes();
  });

  el.addEventListener('pointermove', ev => {
    if (blockMode && blockStart && blockTemp) {
      blockTemp.setBounds(L.latLngBounds(blockStart, toLatLng(ev)));
      return;
    }
    if (isErasing) {
      ev.preventDefault();
      const p = toLatLng(ev);
      eraseAt(p.lat, p.lng);
      return;
    }
    if (!drawMode || !isPointerDown || !currentStroke) return;
    ev.preventDefault();
    const ll = toLatLng(ev);
    const last = currentStroke[currentStroke.length - 1];
    // 太密的点丢掉，不然一条线几千个点，报文会爆
    if (metersBetween(last, [ll.lat, ll.lng]) < 3) return;
    currentStroke.push([ll.lat, ll.lng]);
    redrawStrokes();
  });

  const finish = ev => {
    if (blockMode && blockStart && blockTemp) {
      const b = blockTemp.getBounds();
      blockTemp.remove();
      blockTemp = null;
      blockStart = null;
      // 太小的当成误点，不记
      const dN = metersBetween([b.getSouth(), b.getWest()], [b.getNorth(), b.getEast()]);
      if (dN >= 8) {
        localBlockers.push(blockerRectFromBounds(b));
        drawBlockers();
      }
      return;
    }
    if (isErasing) {
      isErasing = false;
      try { el.releasePointerCapture(ev.pointerId); } catch (e) {}
      redrawStrokes();
      return;
    }
    if (!isPointerDown) return;
    isPointerDown = false;
    currentStroke = null;
    try { el.releasePointerCapture(ev.pointerId); } catch (e) {}
    redrawStrokes();
  };
  el.addEventListener('pointerup', finish);
  el.addEventListener('pointercancel', finish);
  el.addEventListener('pointerleave', finish);

  $('drawStart').onclick = () => setDrawMode(!drawMode);
  $('drawUndo').onclick = () => { strokes.pop(); redrawStrokes(); };
  $('drawErase').onclick = () => {
    eraseMode = !eraseMode;
    $('drawErase').textContent = eraseMode ? '橡皮（开）' : '橡皮';
    // 没有现成的按钮激活类，直接用强调色标一下，省得改一套 CSS
    $('drawErase').style.color = eraseMode ? 'var(--accent)' : '';
    $('drawErase').style.borderColor = eraseMode ? 'var(--accent)' : '';
    setOut(eraseMode ? '橡皮已开：按住划过要删的那一段（12m 内）' : '橡皮已关，回到绘制');
  };
  $('drawClear').onclick = clearDrawing;
  $('drawUse').onclick = () => {
    const merged = useDrawing();
    if (!merged) return;
    setDrawMode(false);
    $('drawInfo').textContent =
      `已采用 ${(strokesLength() / 1000).toFixed(2)} km，点“生成轨迹”或直接提交`;
  };
}

/* 两个轨迹开关：勾上立刻上图，取消立刻摘下来，不用重新规划 */
document.addEventListener('change', (e) => {
  const id = e.target && e.target.id;
  if (id === 'showTrack' && trackLayer) {
    e.target.checked ? trackLayer.addTo(map) : map.removeLayer(trackLayer);
  }
  if (id === 'showRec' && layer) {
    e.target.checked ? layer.addTo(map) : map.removeLayer(layer);
  }
});


;
/* 记录列表、OBS 轨迹、单条详情与坐标探测。加载顺序约束见 js/core.js 头注释。 */
/* ---------- 记录列表 ---------- */
async function loadRecords() {
  $('list').innerHTML = '<div class="empty"><span class="spin"></span> 加载中…</div>';
  try {
    const data = await api('/api/records?page=1&size=20&type=1');
    const rows = pickRows(data);
    if (!rows.length) {
      $('list').innerHTML = '<div class="empty">这个学期还没有跑步记录</div>';
      return;
    }
    $('list').innerHTML = rows.map((r, i) => recHtml(r, i)).join('');
    [...document.querySelectorAll('.rec')].forEach((el, i) => {
      el.onclick = () => selectRec(rows[i], el);
      // 键盘用户也要能开记录：原来是纯 div + onclick，Tab 根本走不到
      el.onkeydown = (ev) => {
        if (ev.key === 'Enter' || ev.key === ' ') {
          ev.preventDefault();
          selectRec(rows[i], el);
        }
      };
    });
    // rrid 点一下复制。它挂在 .rec 里面，不拦一下的话点它也会选中整条记录。
    [...document.querySelectorAll('.rec .rid')].forEach(el => {
      el.onclick = async (ev) => {
        ev.stopPropagation();
        const id = el.dataset.rrid;
        try {
          await navigator.clipboard.writeText(id);
          const t = el.textContent;
          el.textContent = '已复制 ' + id;
          setTimeout(() => { el.textContent = t; }, 1200);
        } catch {
          // 非 https 或没权限时 clipboard 不可用，退回选中文本让用户手动复制
          const r = document.createRange();
          r.selectNodeContents(el);
          const sel = getSelection();
          sel.removeAllRanges();
          sel.addRange(r);
        }
      };
    });
    selectRec(rows[0], document.querySelector('.rec'));
  } catch (e) {
    $('list').innerHTML = '<div class="empty" style="color:var(--bad)">' + esc(e.message) + '</div>';
  }
}

/* 里程读数：统一成公里。
 * 服务端给米（totalDis=2000），个别接口给公里（2.5），单看数字分不清，
 * 用 200 做阈值：跑步记录不可能小于 0.2 km，小于它的一定是公里口径。
 * 后端已经补了 distanceKm，这里是第二道保险（后端没更新时前端也能显示对）。 */
function km(obj, ...keys) {
  if (obj && obj.distanceKm != null && keys[0] === 'totalDistance') return num(obj.distanceKm);
  for (const k of keys) {
    const v = num(obj?.[k]);
    if (v > 0) return v < 200 ? v : v / 1000;
  }
  return 0;
}

/* 列表响应结构在不同版本里可能是 {records:[...]} / {list:[...]} / 直接数组 */
function pickRows(d) {
  if (Array.isArray(d)) return d;
  for (const k of ['records', 'list', 'rows', 'data', 'items']) {
    if (Array.isArray(d?.[k])) return d[k];
  }
  return [];
}

function recHtml(r, i) {
  // 服务端字段是 totalDis（米），后端已归一化出 totalDistance/distanceKm；
  // 这里再兜一层并做量级判断，免得哪天出口改名又变回 0.00 km。
  const dist = km(r, 'totalDistance', 'totalDis', 'total_distance', 'distance');
  const secs = int(r.totalTime ?? r.total_time ?? r.runTime);
  // 服务端判定字段是 complete（bool）。以前读 isValid / status===1，
  // 而服务端根本不给这两个 —— undefined 恒为假，于是每条都显示「未达标」，
  // 哪怕 complete=true、statusInfo 写着「太棒了，恭喜您完成了跑步」。
  const valid = r.complete ?? r.completed ?? r.isValid ?? r.is_valid ?? false;
  const start = r.startTime ?? r.start_time;
  // rrid 必须显示出来。之前它只在代码里当参数用，界面上从来没有过——
  // 结果让用户「把那条记录的 rrid 发我」时，他根本没有任何地方能看到它。
  // 报 issue 时这是唯一能把一条记录指认出来的东西。
  const rid = r.rrid ?? r.id ?? r.recordId;
  return `<div class="rec" data-i="${i}" role="button" tabindex="0"
    aria-label="${dist.toFixed(2)} 公里，${fmtDur(secs)}，${valid ? '有效' : '未达标'}">
    <div class="r1">
      <span class="dist">${dist.toFixed(2)} km</span>
      <span class="tag ${valid ? 'ok' : 'bad'}">${valid ? '有效' : '未达标'}</span>
    </div>
    <div class="r2">
      <span>${fmtDate(start)}</span>
      <span>${fmtDur(secs)}</span>
      <span>${pace(dist, secs)}</span>
    </div>
    ${rid ? `<div class="rid" data-rrid="${esc(rid)}" title="点击复制 rrid">rrid ${esc(rid)}</div>` : ''}
  </div>`;
}

/* ---------- 从 OBS 拉轨迹 ----------
 * 服务端详情接口对工具提交的记录不返回坐标（jsonFromObs=1 → App 查本地库），
 * 但轨迹对象确实在对象存储里，key 规则是 run_data/{rrid/1000000}/{rrid}.json。
 * 用后端 /api/obs/fetch 换 Get 签名下载，浏览器侧用 DecompressionStream('gzip')
 * 解压，再取 run_data.allLocJson。
 */
async function ungzipB64(b64) {
  const bin = Uint8Array.from(atob(b64), c => c.charCodeAt(0));
  const out = new Blob([bin]).stream().pipeThrough(new DecompressionStream('gzip'));
  return await new Response(out).text();
}

/// 把毫秒戳按给定时区偏移格成 YYYYMMDDHH，用来拼 objectKey。
function stampHour(ms, offSec) {
  const d = new Date(ms + offSec * 1000);
  const p = n => String(n).padStart(2, '0');
  return d.getUTCFullYear() + p(d.getUTCMonth() + 1) + p(d.getUTCDate()) + p(d.getUTCHours());
}

/// 从对象存储拉轨迹。**候选 key 逐个试**。
///
/// 这里原来只试 `run_data/{rrid/1000000}/{rrid}.json` 一种，但上传侧用的
/// 是 `run_data/{YYYYMMDDHH}/{uuid}.json`——两套根本不是同一个东西。
/// 一个用 rrid 当文件名、拿前 4 位当「小时段」；另一个用时间戳当小时段、
/// uuid 当文件名。只试一种，另一边传上去就等于白传。
///
/// 所以按可能性从高到低排一串候选，命中就停。真机记录的 key 规则始终
/// 没有硬证据（obs.rs 和前端注释各说一套，都说自己是实测），穷举比我
/// 们继续猜便宜——每个对象才几 KB。
async function obsTrack(rrid, detail) {
  const d = detail || {};
  const uuid = d.uuid || d.runUuid || d.run_uuid || d.fileId;
  const st = num(d.startTime) || num(d.start_time);

  const cands = [];
  // ① 真机格式（前端注释的说法）：rrid 前 4 位当小时段
  cands.push('run_data/' + Math.floor(rrid / 1000000) + '/' + rrid + '.json');
  // ② 我们上传的格式：本地时区（UTC+8）小时段 + uuid
  if (uuid && st) cands.push('run_data/' + stampHour(st, 8 * 3600) + '/' + uuid + '.json');
  // ③ 同一套的 UTC 版本（上传时两份都传了）
  if (uuid && st) cands.push('run_data/' + stampHour(st, 0) + '/' + uuid + '.json');
  // ④ rrid 前 6 位（万一小时段是 YYYYMM 而不是 YYYYMMDD）
  cands.push('run_data/' + Math.floor(rrid / 10000) + '/' + rrid + '.json');
  // ⑤ 兜底目录
  if (uuid && st) cands.push('runData/' + (d.uid || '') + '/' + (d.sportType || 1) + '/' + Math.floor(st / 1000) + '_' + uuid + '.txt');

  for (const key of cands) {
    try {
      const j = await api('/api/obs/fetch', { method: 'POST', body: JSON.stringify({ key }) });
      const obj = j.data ?? j;
      if (!obj || !obj.run_data) continue;
      const wrap = JSON.parse(await ungzipB64(obj.run_data));
      const raw = wrap.allLocJson;
      const arr = typeof raw === 'string' ? JSON.parse(raw) : raw;
      if (!Array.isArray(arr) || arr.length < 2) continue;
      // 走和 findTrack 同一个解析器：gLat/gLng 优先、占位（-1/0）剔除、
      // 输出 [lat, lng]。
      // 原来这里是 `num(p.gLat) || num(p.lat)` + `.filter(p => p.lat && p.lng)`：
      // 判的是「有没有值」，而 -1 是真值，于是 -1,-1 全留下来，整条轨迹
      // 又被画回几内亚湾——兜底路径本身也是坏的。
      const pts = parseCoordArray(arr);
      if (pts.length > 1) {
        console.log('[obs] 命中 key:', key, '点数', pts.length);
        return pts;
      }
    } catch (e) {
      // 404 就是没这个对象，继续试下一个
    }
  }
  console.warn('[obs] 全部候选 key 都没取到轨迹:', cands);
  return null;
}

/* ---------- 单条详情 ---------- */
async function selectRec(r, el) {
  document.querySelectorAll('.rec').forEach(x => x.classList.remove('sel'));
  if (el) el.classList.add('sel');
  const rrid = r.rrid ?? r.id ?? r.recordId;
  layer.clearLayers();
  $('detail').innerHTML = '<span class="spin"></span> 加载轨迹…';
  if (!rrid) { $('detail').textContent = '这条记录没有 rrid'; return; }

  try {
    const d = await api('/api/record/' + rrid);
    let pts = findTrack(d);
    // 服务端详情不带轨迹点（jsonFromObs=1 时 App 也去查手机本地库），
    // 但轨迹对象一直在 OBS 里：key 是 run_data/{rrid/1000000}/{rrid}.json。
    // 拉下来 → gzip 解压 → 取 run_data.allLocJson → 就能画线。
    //
    // 兜底判据是「**有没有有效点位**」，不是「数组里有没有东西」：
    // findTrack → parseCoordArray 只会吐出通过 valid() 的点，所以 pts.length
    // 就是有效点数，0 才代表接口真的没带坐标。以前写的是 pts.length <= 1，
    // 而 -1,-1 也算有效点（|-1| ≤ 90 当然过），114 个假点把数组塞满，
    // 这里永远判不出「没点位」，OBS 兜底就再也走不到了。
    if (pts.length === 0) {
      $('detail').innerHTML = '<span class="spin"></span> 从 OBS 拉轨迹…';
      const obs = await obsTrack(rrid, d);
      if (obs && obs.length) pts = obs;
    }
    if (pts.length > 1) {
      const line = L.polyline(pts, { color: '#4493f8', weight: 4, opacity: .9 }).addTo(layer);
      L.circleMarker(pts[0], { radius: 6, color: '#3fb950', fillOpacity: 1 }).addTo(layer);
      L.circleMarker(pts[pts.length - 1], { radius: 6, color: '#f85149', fillOpacity: 1 }).addTo(layer);
      map.fitBounds(line.getBounds(), { padding: [24, 24] });
      map.invalidateSize();
      $('detail').innerHTML = detailHtml(d, pts.length);
    } else {
      // 画不出线时**不要移动地图**。这里原来 setView 到成都 (30.5,104.0)，
      // 一个东北某平原校区的记录点进去，地图直接跳到四川，比不画线更迷惑。
      // 保持当前视图即可，用户自己知道这条记录在哪跑的。
      $('detail').innerHTML = detailHtml(d, pts.length) +
        (pts.length === 1
          ? '<div style="margin-top:8px;color:var(--dim)">这条记录只有 1 个有效点位，连不成线。' +
            '（按「有有效点位就不去 OBS」的规则，这里不再兜底。）</div>'
          : '<div style="margin-top:8px;color:var(--dim)">OBS 里也没有这条记录的轨迹对象：' +
            '要么当时上传失败，要么 objectKey 对不上（旧版时区不稳，实测 11-07 那批 ' +
            'UTC+8 的 key 全是 404）。这条记录在哪儿都画不出线。</div>');
    }
  } catch (e) {
    $('detail').innerHTML = '<span style="color:var(--bad)">' + esc(e.message) + '</span>';
  }
}

function detailHtml(d, n) {
  const g = (k, alt) => d[k] ?? alt;
  const dist = km(d, 'totalDistance', 'totalDis', 'total_distance');
  const vdist = km(d, 'validDistance', 'validDis', 'valid_distance');
  const secs = int(g('totalTime', g('total_time')));
  const vsecs = int(g('validTime', g('valid_time')));
  const cal = int(g('calorie'));
  const freq = int(g('avgStepFreq', g('avg_step_freq', g('stepFreq'))));
  const reason = g('unCompleteReason', g('uncomplete_reason'));
  // reasonList 是逐条规则的判定：complete=false 的那几条就是没达标的原因
  const reasons = Array.isArray(d.reasonList)
    ? d.reasonList.filter(x => x && x.complete === false && x.reason).map(x => x.reason)
    : [];
  // rrid 放第一行：报 issue 时它是最常被要的东西，藏在列表里翻起来麻烦
  const rid = g('rrid', g('recordId', g('id')));
  const rows = [
    ...(rid ? [['记录编号', 'rrid ' + rid]] : []),
    ['总距离', dist.toFixed(2) + ' km'],
    ['有效距离', vdist.toFixed(2) + ' km'],
    ['总时长', fmtDur(secs)],
    ['有效时长', fmtDur(vsecs)],
    ['配速', pace(dist, secs)],
    ['步频', freq ? freq + ' 步/分' : '—'],
    ['消耗', cal ? cal + ' 千卡' : '—'],
    ['轨迹点', n ? n + ' 个' : '无'],
  ];
  if (reasons.length) rows.push(['未通过规则', reasons.join('、')]);
  else if (reason) rows.push(['未达标原因', String(reason)]);
  // jsonFromObs=1 表示这条记录的轨迹在 App 本地库里，服务端不存点——详情页
  // 拉不到坐标是正常的，不是上传失败（见 docs/notes/TRAJECTORY-DISPLAY.md）。
  if (d.jsonFromObs === 1 && n === 0) {
    rows.push(['轨迹来源', 'App 本地库（服务端不存轨迹点）']);
  }
  return '<div class="kv">' + rows.map(([k, v]) => `<span>${k}</span><span>${esc(String(v))}</span>`).join('') + '</div>';
}

/* ---------- 轨迹自动探测 ----------
 * 服务端字段名不稳定，递归扫描 JSON：
 *   1. 形如 "lng,lat,lng,lat,..." 的字符串
 *   2. 形如 [[lng,lat], ...] 的数组
 *   3. 形如 [{lat,lng|lon|latitude,longitude}, ...] 的对象数组
 *      —— 真机那批点位是 {lat:-1, lng:-1, gLat, gLng}，字段名与占位值都由
 *      coordOf 处理（gLat/gLng 优先，-1/0 一律当占位丢弃）。
 * 取**有效点数最多**的那一个（parseCoordArray 只返回通过 valid() 的点，
 * 所以「数组很长但全是 -1」不会再赢过一段短的真轨迹）。
 */
function findTrack(obj) {
  let best = [];
  const visit = (v, depth) => {
    if (depth > 6 || v == null) return;
    if (typeof v === 'string') {
      const pts = parseCoordString(v);
      if (pts.length > best.length) best = pts;
      return;
    }
    if (Array.isArray(v)) {
      const pts = parseCoordArray(v);
      if (pts.length > best.length) best = pts;
      v.forEach(x => visit(x, depth + 1));
      return;
    }
    if (typeof v === 'object') {
      Object.values(v).forEach(x => visit(x, depth + 1));
    }
  };
  visit(obj, 0);
  return best;
}

/// 占位坐标的哨兵值。
///
/// 真机的点位对象长这样（OBS 里 25 个字段那份，见
/// re/zjwh740/evidence/obs_real_20261002.json）：
///   { lat: -1.0, lng: -1.0, gLat: "48.123456", gLng: "104.123456", ... }
/// `lat`/`lng` 固定填 -1，是 App 的「未定位」哨兵；真实坐标在 gLat/gLng。
/// 服务端另有一批响应把 lat/lon 填 0（api/coord.rs 顶部注释写了）。
/// 这两个值都不是坐标，不能拿来画图、也不能算「有点位」。
function isPlaceholderCoord(v) {
  return v === 0 || v === -1;
}

function valid(lat, lng) {
  return Number.isFinite(lat) && Number.isFinite(lng) &&
         Math.abs(lat) <= 90 && Math.abs(lng) <= 180 &&
         !isPlaceholderCoord(lat) && !isPlaceholderCoord(lng);
}

/// 取一个坐标字段的数值。空值给 NaN（不是 0，0 在这里是哨兵），字符串
/// "48.123456" 也认——真机把 gLat/gLng 序列化成字符串，这里必须能转。
function coordNum(v) {
  if (v === null || v === undefined || v === '') return NaN;
  return Number(v);
}

/// 从任意点位对象里取出 [lat, lng]（有效坐标）；取不到给 null。
///
/// 规则：**成对**按优先级找，第一对通过 valid() 的就是它——
///   ① gLat/gLng   真机与 OBS 的真实坐标（GCJ-02，可能是字符串）
///   ② gcjLat/gcjLng  /api/plan 的打卡点（GCJ-02，对得上高德瓦片）
///   ③ glat/glng、glat/glon   围栏 / 采样点的 GCJ-02 写法
///   ④ lat/lng、lat/lon、latitude/longitude   兜底（多为 BD-09，且常是占位）
/// 必须成对取：gLat 是 GCJ-02、lat 是 BD-09，跨套拼出来的点会差几百米。
/// 一对都过不了 valid()（比如全是 -1）就返回 null——这个点没有坐标。
/// 点是否在多边形内（射线法）。和 Rust 那边 `fence_route::contains`
/// 同一套判定，用于在**保存禁区时**就发现「这块盖住了打卡点」。
function pointInPoly(poly, lat, lng) {
  if (!Array.isArray(poly) || poly.length < 3) return false;
  let inside = false;
  for (let i = 0, j = poly.length - 1; i < poly.length; j = i++) {
    const yi = poly[i][0], xi = poly[i][1];
    const yj = poly[j][0], xj = poly[j][1];
    if (((yi > lat) !== (yj > lat)) && (lng < (xj - xi) * (lat - yi) / (yj - yi) + xi)) {
      inside = !inside;
    }
  }
  return inside;
}

function coordOf(p) {
  if (!p || typeof p !== 'object') return null;
  const pairs = [
    [p.gLat, p.gLng],
    [p.gcjLat, p.gcjLng],
    [p.glat, p.glng], [p.glat, p.glon],
    [p.lat, p.lng], [p.lat, p.lon],
    [p.latitude, p.longitude], [p.latitude, p.lon],
  ];
  for (const [a, b] of pairs) {
    const lat = coordNum(a), lng = coordNum(b);
    if (valid(lat, lng)) return [lat, lng];
  }
  return null;
}

function parseCoordString(s) {
  if (s.length < 20 || !/[\d.]/.test(s)) return [];
  // 常见：lng,lat,lng,lat,... 或 lng,lat;lng,lat
  const nums = s.split(/[;,\s]+/).map(Number).filter(n => Number.isFinite(n));
  if (nums.length < 4) return [];
  const out = [];
  for (let i = 0; i + 1 < nums.length; i += 2) {
    const a = nums[i], b = nums[i + 1];
    // 判断哪个是纬度：国内 lat 在 18~54，lng 在 73~136
    if (valid(b, a) && Math.abs(b) < 60) out.push([b, a]);
    else if (valid(a, b) && Math.abs(a) < 60) out.push([a, b]);
  }
  return out;
}

function parseCoordArray(arr) {
  if (!arr.length) return [];
  const first = arr[0];
  if (Array.isArray(first) && first.length >= 2) {
    const out = [];
    for (const p of arr) {
      const a = Number(p[0]), b = Number(p[1]);
      if (valid(b, a) && Math.abs(b) < 60) out.push([b, a]);
      else if (valid(a, b) && Math.abs(a) < 60) out.push([a, b]);
    }
    return out;
  }
  if (first && typeof first === 'object') {
    const out = [];
    for (const p of arr) {
      // 字段名交给 coordOf：gLat/gLng 优先，占位（-1/0）剔除。
      // 以前这里只认 lat/latitude + lng/lon/longitude，真机那批点位
      // lat=-1,lng=-1 全部通过 valid()，114 个假点照样当成有效轨迹。
      const ll = coordOf(p);
      if (ll) out.push(ll);
    }
    return out;
  }
  return [];
}

/* ---------- 格式化 ---------- */
const num = v => { const n = Number(v); return Number.isFinite(n) ? n : 0; };
const int = v => Math.round(num(v));
const esc = s => String(s).replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
function fmtDate(ms) {
  const n = num(ms);
  if (!n) return '—';
  const d = new Date(n < 1e12 ? n * 1000 : n);
  const p = x => String(x).padStart(2, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}
function fmtDur(sec) {
  const s = int(sec);
  if (!s) return '—';
  const m = Math.floor(s / 60);
  return `${m}′${String(s % 60).padStart(2, '0')}″`;
}
function pace(km, sec) {
  if (!km || !sec) return '—';
  const p = sec / km;
  const m = Math.floor(p / 60), s = Math.round(p % 60);
  return `${m}′${String(s).padStart(2, '0')}″/km`;
}


;
/* 启动入口：登录态判定、控制台解锁、账号选择与 boot()。加载顺序约束见 js/core.js 头注释。 */
/* ---------- 启动 ---------- */
function showLogin() {
  $('app').style.display = 'none';
  $('picker').style.display = 'none';
  $('login').style.display = '';
}

function showConsoleUnlock(rejected) {
  showLogin();
  $('consoleMsg').textContent = rejected ? '控制台口令不正确，请重试' : '';
  rememberConsoleToken('');
  $('accountLogin').hidden = true;
  $('consoleUnlock').hidden = false;
  $('consoleToken').focus();
}

async function boot(candidate) {
  let me;
  try {
    me = await api('/api/me', candidate ? { headers: { 'X-Pace-Token': candidate } } : undefined);
  } catch (e) {
    // Only the console password failure is 401 + console_auth; a vendor session
    // expiring is 401 + auth and must show its message instead of the unlock box.
    if (e.status === 401 && e.kind === 'console_auth') {
      showConsoleUnlock(candidate || consoleToken);
      return;
    }
    if (e.status !== 200) {
      if (candidate) {
        $('consoleMsg').textContent = e.message;
      } else {
        showLogin();
        setMsg(e.message, 'err');
      }
      return;
    }
  }
  if (candidate) rememberConsoleToken(candidate);
  $('consoleUnlock').hidden = true;
  $('accountLogin').hidden = false;
  if (me) {
    $('picker').style.display = 'none';
    enter(me);
    await loadAccounts();
    return;
  }
  // 未登录时优先显示已有账号的选择界面。
  showLogin();
  try {
    const r = await api('/api/accounts');
    const usable = (r.accounts || []).filter(a => a.hasPassword);
    if (usable.length) showPicker(usable, r);
  } catch (e) {
    if (e.status === 401 && e.kind === 'console_auth') showConsoleUnlock(consoleToken);
    else setMsg(e.message, 'err');
  }
}

$('consoleUnlock').onsubmit = async (e) => {
  e.preventDefault();
  const input = $('consoleToken');
  const btn = $('consoleUnlockBtn');
  if (!input.value || btn.disabled) return;
  const candidate = input.value;
  input.value = '';
  $('consoleMsg').textContent = '';
  btn.disabled = true;
  try {
    await boot(candidate);
  } finally {
    btn.disabled = false;
  }
};

function showPicker(list, r) {
  $('login').style.display = 'none';
  const box = $('picker');
  box.style.display = 'flex';
  box.innerHTML = `
    <div class="pick-card">
      <h1>选择账号</h1>
      <p class="sub">库里存了 ${list.length} 个账号，点一下直接登录</p>
      ${list.map(a => `
        <button class="ghost pick-item" data-id="${esc(a.id)}">
          <b>${esc(a.label)}</b>
          <span class="sub2">${esc(a.username)} · ${esc(a.school || '—')}</span>
        </button>`).join('')}
      <button class="ghost" id="pickOther" style="width:100%;margin-top:6px">用其他账号登录</button>
      <div class="msg" id="pickMsg"></div>
    </div>`;

  box.querySelectorAll('button[data-id]').forEach(b => {
    b.onclick = async () => {
      if (b.disabled) return;
      // 登录请求没结算前禁用本卡片所有账号按钮，避免双击/连点重复提交
      box.querySelectorAll('button[data-id]').forEach(x => { x.disabled = true; });
      const m = $('pickMsg');
      m.textContent = '登录中…';
      m.className = 'msg';
      try {
        const res = await api('/api/accounts/' + encodeURIComponent(b.dataset.id) + '/login', { method: 'POST' });
        box.style.display = 'none';
        $('picker').innerHTML = '';
        enter({ name: res.name, uid: res.uid });
        await loadAccounts();
      } catch (e) {
        m.textContent = e.message;
        m.className = 'msg err';
        box.querySelectorAll('button[data-id]').forEach(x => { x.disabled = false; });
      }
    };
  });
  $('pickOther').onclick = () => {
    box.style.display = 'none';
    box.innerHTML = '';
    $('login').style.display = 'flex';
  };
}

boot();
