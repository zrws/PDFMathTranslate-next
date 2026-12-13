// Run with Playwright Core 1.65.2 on NODE_PATH and a local Chrome installation.
// node tests/native/easyui-layout.cjs desktop/EasyUi.Web/dist .local/ui-evidence
// All desktop calls are simulated. No browser request leaves the test server.
const { chromium } = require('playwright-core');
const assert = require('node:assert/strict'),
  fs = require('node:fs'),
  path = require('node:path');
assert(process.argv[2] && process.argv[3], 'Pass a build directory and an output directory');
const root = path.resolve(process.argv[2]),
  dest = path.resolve(process.argv[3]);
fs.mkdirSync(dest, { recursive: true });
const long =
  'Assessing_Facial_Image_Quality_via_Dual_Set_Degradation_Learning_and_CVPR_2024_paper_'.repeat(2);
const name = long + '.pdf',
  model = 'large-model-id-' + long,
  channel = '校内机器翻译网关-' + long,
  directory = 'D:\\数据\\' + long;
const label = (code, label) => ({ code, label });
const task = {
  id: 'a',
  filename: name,
  status: 'done',
  phase: 'finalizing',
  statusLabel: '已完成',
  stage: '已完成',
  error: '',
  progress: 100,
  terminal: true,
  articleKey: 'abc',
  articleTitle: long,
  createdLabel: '2026-12-12 09:30',
  channelName: channel,
  languages: '英文 → 简体中文',
  kinds: ['dual', 'mono'],
  savedFiles: [{ filename: name, fullPath: directory + '\\' + name, format: 'dual' }],
};
const data = {
  host: 'rust',
  ready: true,
  assetsReady: true,
  serviceState: '已连接',
  syncState: '进度实时同步',
  notice: '',
  assetsState: '资源已就绪',
  assetsProgress: 100,
  effectivePolicy: '本地线程 4',
  versionDescription: '版本 2.10.0',
  canSubmit: true,
  importBusy: false,
  submitLabel: '开始翻译',
  batchSummary: '',
  languageSummary: '',
  workSaveDestination: directory,
  pages: '',
  allPages: true,
  dual: true,
  mono: false,
  autoTerms: true,
  saveDirectory: directory,
  taskDirectory: directory,
  useSourceDirectory: false,
  source: 'en',
  target: 'zh-CN',
  languages: [label('en', '英语')],
  targets: [label('zh-CN', '简体中文')],
  channels: [
    { id: '1', name: channel, summary: '网关', service: 'OpenAICompatible', model, apiKeySet: true },
    {
      id: '2',
      name: '第二渠道',
      summary: '本地',
      service: 'OpenAICompatible',
      model: 'model 2',
      apiKeySet: false,
    },
  ],
  selectedChannel: '1',
  activeChannelName: channel,
  activeModel: model,
  activeChannelId: '1',
  channelGuides: {
    OpenAICompatible: {
      endpoint: true,
      key: true,
      model: true,
      probe: true,
      defaultUrl: 'https://example.org/v1',
    },
  },
  channelName: channel,
  channelState: '已连接',
  service: 'OpenAICompatible',
  services: ['OpenAICompatible'],
  baseUrl: 'https://example.org/v1',
  model,
  detectedModels: [model, 'model 2'],
  apiKeyState: '已保存',
  clearChannelKey: false,
  keyReset: 0,
  qps: '4',
  tiers: [label('balanced', '均衡')],
  tier: 'balanced',
  autoCheckUpdates: true,
  updateState: '当前已是最新版本。',
  canDownloadUpdate: false,
  canInstallUpdate: false,
  dark: false,
  reduceMotion: true,
  theme: 'light',
  themes: [label('light', '浅色')],
  selectedFile: '1',
  files: [
    { id: '1', filename: name, pages: 23, bytes: 1234 },
    { id: '2', filename: '第二篇.pdf', pages: 9, bytes: 1048576 },
  ],
  tasks: [task],
  selectedTask: task.id,
  summary: '',
  moreHistory: false,
  exportDirectory: directory,
  exportDestination: directory,
  exportToSource: false,
  exportDual: true,
  exportMono: false,
  exportGlossary: false,
  hasSourceDirectory: true,
  hasDualOutput: true,
  hasMonoOutput: true,
  hasGlossaryOutput: false,
  canExport: true,
  canCancel: false,
  canRetry: false,
  dataDirectory: directory,
  glossaryRows: [{ source: long, target: '试验译文', file: name }],
};
(async () => {
  const browser = await chromium.launch({
    executablePath: process.env.CHROME_PATH || 'C:/Program Files/Google/Chrome/Application/chrome.exe',
    headless: true,
    args: ['--disable-background-networking'],
  });
  try {
    const p = await browser.newPage({ viewport: { width: 1100, height: 780 }, reducedMotion: 'reduce' });
    p.setDefaultTimeout(8500);
    const errors = [];
    p.on('pageerror', (e) => {
      errors.push(e.message);
      console.error(e.message);
    });
    await p.route('**/*', async (route) => {
      const url = new URL(route.request().url());
      if (url.origin !== 'https://pdfmathtranslate.local') return route.abort();
      const file = path.resolve(root, '.' + url.pathname);
      if (!file.startsWith(root + path.sep) || !fs.existsSync(file)) return route.abort();
      await route.fulfill({ path: file });
    });
    await p.addInitScript((state) => {
      const clients = [];
      window.confirmed = [];
      const send = (data) => clients.forEach((f) => f({ data }));
      const refresh = () => send({ type: 'state', data: structuredClone(state) });
      window.chrome = window.chrome || {};
      window.chrome.webview = {
        addEventListener: (_, f) => clients.push(f),
        postMessage({ id, action, data }) {
          if (action === 'ready') return refresh();
          let value = { success: true };
          if (action === 'command' && ['deleteChannel', 'clearHistory'].includes(data.name)) {
            window.confirmed.push(data.name);
            return setTimeout(() => send({ type: 'reply', id, ok: true, data: value }), 320);
          }
          if (action === 'preview')
            value = {
              image:
                'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIW2P4//8/AwAI/AL+KDv0AAAAAElFTkSuQmCC',
              page: 1,
              pages: 23,
            };
          if (action === 'modelCalls')
            value = {
              rows: [
                {
                  id: 1,
                  started: 1745600000,
                  kind: 'translation',
                  status: 'ok',
                  duration: 1,
                  channel: state.activeChannelName,
                  model: state.model,
                  filename: state.files[0].filename,
                  task_id: 'a',
                  code: '',
                  input_tokens: 22,
                  output_tokens: 51,
                },
              ],
              next: null,
            };
          if (action === 'modelCalls' && data.grouped && !data.document)
            value = { rows: [], next: null, groups: [{ id: 'file1', started: 1745600000, filename: state.files[0].filename, channel: state.activeChannelName, tasks: 2, count: 3, failures: 0 }] };
          if (action === 'selectChannel') {
            state.selectedChannel = data.id;
            const channel = state.channels.find((c) => c.id === data.id);
            state.channelName = channel.name;
            state.model = channel.model;
            refresh();
          }
          if (action === 'command' && data.name === 'activateChannel') {
            state.activeChannelId = state.selectedChannel;
            state.activeChannelName = state.channelName;
            state.activeModel = state.model;
            refresh();
          }
          if (action === 'command' && data.name === 'toggleTheme') {
            state.dark = !state.dark;
            refresh();
          }
          send({ type: 'reply', id, ok: true, data: value });
        },
      };
    }, data);
    await p.goto('https://pdfmathtranslate.local/index.html');
    await p.locator('h1').waitFor();
    const goto = async (title) => {
      const menu = p.getByRole('button', { name: '打开导航' });
      if (await menu.isVisible()) await menu.click();
      await p.getByRole('link', { name: title, exact: true }).click();
      await p.getByRole('heading', { name: title, exact: true, level: 1 }).waitFor();
      await p.waitForTimeout(350);
    };
    const button = (name) => p.getByRole('button', { name, exact: true });
    const results = [];
    await p.setViewportSize({ width: 768, height: 700 });
    await goto('模型渠道');
    assert(await button('删除所选渠道').isDisabled());
    await button('第二渠道').click();
    for (const [title, accept, action] of [
      ['删除所选渠道', '确认删除', 'deleteChannel'],
      ['清除终态历史', '确认清除', 'clearHistory'],
    ]) {
      if (action === 'clearHistory') await goto('任务队列');
      const trigger = button(title);
      const dialog = p.getByRole('dialog', { name: title });
      const count = await p.evaluate(() => window.confirmed.length);
      await trigger.click();
      await dialog.waitFor();
      await p.waitForTimeout(550);
      assert(
        await p.evaluate(() => {
          const nav = document.querySelector('nav');
          return !!nav && !nav.contains(document.elementFromPoint(innerWidth / 2, 44));
        }),
        'navigation above dialog',
      );
      await p.screenshot({ path: path.join(dest, action + '.png') });
      await p.keyboard.press('Escape');
      await dialog.waitFor({ state: 'hidden' });
      await p.waitForTimeout(80);
      assert(await trigger.evaluate((el) => el === document.activeElement), 'focus restore ' + title);
      await trigger.click();
      await button('取消').click();
      assert.equal(await p.evaluate(() => window.confirmed.length), count);
      await trigger.click();
      await button(accept).dblclick();
      await dialog.waitFor({ state: 'hidden' });
      assert.equal(await p.evaluate(() => window.confirmed.length), count + 1);
      assert.equal(await p.evaluate(() => window.confirmed.at(-1)), action);
    }
    await goto('模型渠道');
    await p.locator('main aside button').filter({ hasText: channel }).click();
    await goto('翻译工作台');
    assert.equal(
      await p.getByRole('progressbar', { name: '翻译进度' }).getAttribute('aria-valuenow'),
      '100',
    );
    for (const width of [640, 768, 820, 900, 980, 1150, 1366]) {
      await p.setViewportSize({ width, height: width <= 820 ? 620 : 800 });
      for (const [index, title] of [
        '翻译工作台',
        '文档输出',
        '术语表',
        '任务队列',
        '模型渠道',
        '调用记录',
        '设置',
      ].entries()) {
        await goto(title);
        if (width < 900 && index === 0) {
          await button('翻译设置').click();
          assert(
            await p
              .locator('#translation-options')
              .evaluate(
                (el) => el.getBoundingClientRect().top < innerHeight && el === document.activeElement,
              ),
          );
          await p.locator('[data-motion]').evaluate((el) => el.scrollTo(0, 0));
        }
        if (index === 5) {
          await button('查看调用').click();
          await button('返回文件列表').click();
          await button('查看调用').click();
        }
        if (index === 3 || index === 5) {
          await button('展开详情').click();
          await p.waitForTimeout(400);
        }
        if (index === 6) {
          await button('数据与维护').click();
          const dialog = p.getByRole('dialog', {name:'数据与维护'});
          await dialog.getByText(/应用数据目录/).waitFor({timeout:3000});
          await p.keyboard.press('Escape');
          await dialog.waitFor({state:'hidden',timeout:3000});
        }
        if (index === 1) await p.locator('[data-component="ExpandableDataRow"] button').first().click();
        const r = await p.evaluate(() => {
          const sc = document.querySelector('[data-motion]'),
            nav = document.querySelector('nav'),
            settings = document.querySelector('main aside');
          const buttons = [
            ...document.querySelectorAll(
              'main button,main [role=button],nav a,nav button,main input,main select',
            ),
          ];
          const overflow = buttons
            .filter((el) => {
              let b = el.getBoundingClientRect();
              return (
                b.width && b.height && (b.left < -1 || b.right > innerWidth + 1) && !el.closest('table')
              );
            })
            .map((el) => (el.getAttribute('aria-label') || el.innerText || el.tagName).slice(0, 18));
          const table = document.querySelector('main table');
          const cut = table ? Math.max(0, table.scrollWidth - table.parentElement.clientWidth) : 0;
          const a = document.querySelector('[aria-label=文件导入]')?.getBoundingClientRect(),
            b = settings?.getBoundingClientRect();
          return {
            cut,
            extra: sc.scrollWidth - sc.clientWidth,
            nav: nav.scrollWidth - nav.clientWidth,
            controls: overflow,
            settings: b && Math.round(b.top),
            overlap: !!(
              a &&
              b &&
              a.right > b.left + 0.5 &&
              a.bottom > b.top + 0.5 &&
              b.bottom > a.top + 0.5
            ),
          };
        });
        results.push({ width, title, ...r });
        if ([640, 768, 980, 1366].includes(width))
          await p.screenshot({ path: path.join(dest, width + '-' + index + '.png') });
      }
    }
    for (const width of [768, 980, 1366]) {
      await p.setViewportSize({ width, height: 760 });
      if (width === 768) await button('切换深色').click();
      if (width === 1366) await button('切换浅色').click();
      await goto('模型渠道');
      await p.locator('[data-component="ModelPicker"] button').first().click();
      const list = p.getByRole('listbox');
      await list.waitFor();
      await p.waitForTimeout(400);
      assert(await list.evaluate((el) => el.scrollWidth <= el.clientWidth + 1), 'model list overflow');
      await p.screenshot({ path: path.join(dest, width + '-models.png') });
      await p.keyboard.press('Escape');
      await p.getByRole('dialog').waitFor({ state: 'hidden' });
      for (const name of ['第二渠道', channel]) {
        await p.locator('main aside button').filter({ hasText: name }).click();
        await button('切换到此渠道').click();
        await p.locator('main aside button[aria-pressed=true]').locator('[aria-label="默认渠道"]').waitFor();
        await goto('翻译工作台');
        await p.locator('main aside p').filter({ hasText: name }).first().waitFor();
        assert(await p.locator('[data-motion]').evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
        assert(
          await p.evaluate(() => {
            const a = document.querySelector('[aria-label=文件导入]').getBoundingClientRect(),
              b = document.querySelector('main aside').getBoundingClientRect();
            return a.right <= b.left || a.bottom <= b.top;
          }),
        );
        if (name === channel) await p.screenshot({ path: path.join(dest, width + '-switched.png') });
        await button('渠道管理').click();
      }
    }
    console.log(
      'grids',
      results.filter((r) => r.title === '翻译工作台'),
    );
    console.log(
      'issues',
      results
        .filter((r) => r.extra > 1 || r.nav > 1 || r.overlap || r.controls.length)
        .map((r) => [r.width, r.title, r.extra, r.nav, r.controls]),
    );
    fs.writeFileSync(path.join(dest, 'measurements.json'), JSON.stringify({ results, errors }, null, 2));
    assert.equal(errors.length, 0);
    assert.deepEqual(
      results.filter((r) => r.extra > 1 || r.nav > 1 || r.overlap || r.controls.length || r.cut > 1),
      [],
    );
  } finally {
    await browser.close();
  }
})().catch((e) => {
  console.error(e.stack);
  process.exitCode = 1;
});
