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
  peakRssBytes: 450 * 1024 * 1024,
  totalSeconds: 91.3,
  layoutCacheHits: 8,
  mainTokens: 45280,
  termTokens: 671,
  skippedScans: 1,
  extractionComplete: false,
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
  versionDescription: '版本 2.11.0',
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
      defaultModel: 'test-model',
      types: {openai_compatible_enable_json_mode:'bool',openai_compatible_timeout:'int'},
      defaults: {openai_compatible_enable_json_mode:true,openai_compatible_timeout:null},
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
  glossaryRows: [{ rowKey:'1-0',source: long, target: '试验译文', file: name }],
  glossaryPageSize: 25, glossaryOffset: 0, glossaryTotal: 700000, glossaryQuery: '',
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
      window.review = state;
      window.replace = patch=>{Object.assign(state,patch);refresh()};
      window.retries = 0;
      window.browseCount = 0;
      window.previewCount = 0;
      window.settingsPatch = data => send({type:'patch',data});
      window.changeUpdates = (supportsUpdates) =>
        send({type:'patch',data:{supportsUpdates},changedTasks:[]});
      window.changeProgress = (id,progress) =>
        send({type:'patch',data:{},changedTasks:[[0,{...state.tasks[0],id,progress}]]});
      window.chrome = window.chrome || {};
      window.chrome.webview = {
        addEventListener: (_, f) => clients.push(f),
        postMessage({ id, action, data }) {
          if (action === 'ready') return refresh();
          if (action === 'browsePdf') window.browseCount++;
          if (action === 'preview') window.previewCount++;
          if (action === 'taskAction' && data.name==='cancel') window.cancelledTask=data.id;
          if (action === 'command' && data.name==='saveProfile' && window.saveFailure)
            return send({type:'reply',id,ok:false,data:window.saveFailure});
          let value = { success: true };
          if(action==='taskAction'&&data.name==='retry'){
            window.retries++;
            return setTimeout(()=>send({type:'reply',id,ok:true,data:value}),420);
          }
          if(action==='previewTask')window.replace({selectedFile:null,selectedTask:data.id});
          if(action==='selectFile')window.replace({selectedFile:data.id});
          if(action==='preview'&&data.page===2)return send({type:'reply',id,ok:false,data:'本页读取失败'});
          if(action==='field'&&data.field==='qps')window.replace({qps:data.value});
          if(action==='command'&&data.name==='saveSettings'){
            if(state.qps==='0')return send({type:'reply',id,ok:false,data:'QPS 需为 1–1000 的整数。'});
            window.replace({notice:'设置已保存。'});
          }
          if (action === 'advancedDirty') window.advancedDirty = data.dirty;
          if (action === 'field' && data.field === 'service') {
            if (data.confirmed) window.switchedService = data.value;
            else value = {confirmSwitch:true};
          }
          if (action === 'command' && ['deleteChannel', 'clearHistory'].includes(data.name)) {
            window.confirmed.push(data.name);
            return setTimeout(() => send({ type: 'reply', id, ok: true, data: value }), 320);
          }
          if (action === 'discardCredential' && data?.leaving && window.draftPending) {
            if (data.confirmed) window.draftPending = false;
            else value = { unsaved: true };
          }
          if (action === 'readAdvanced') {
            value={
              active_channel_id:'1',active_channel_revision:4,active_channel_name:state.activeChannelName,
              rpc_doclayout:'https://layout.invalid/api',
              service: 'OpenAICompatible',provider_options:{openai_compatible_enable_json_mode:true},
              term_services: ['OpenAICompatible'],term_service:'OpenAICompatible',term_api_key_set:true,
              term_base_url:'https://example.org/v1',term_model:'test-model',term_provider_options:{},
              min_text_length:5,short_line_split_factor:0.8,non_formula_line_iou_threshold:0.6,
              figure_table_protection_threshold:0.9,skip_clean:true
            };
          }
          if (action === 'saveAdvanced') window.advanced = data;
          if (action === 'deleteGlossary') window.deleted = data;
          if (action === 'loadGlossary') {
            if (data?.offset !== undefined) {
              state.glossaryOffset = data.offset;
              state.glossaryTotal = data.q ? 1 : 700000;
              state.glossaryQuery = data.q;
              state.glossaryRows = [{ rowKey:'2-0',source: data.q || (data.offset ? '结果 ' + data.offset : state.files[0].filename), target: '试验译文', file: state.files[0].filename }];
            }
            refresh();
          }
          if (action === 'preview')
            value = {
              image:
                'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIW2P4//8/AwAI/AL+KDv0AAAAAElFTkSuQmCC',
              page: data.page,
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
    // The Windows title bar and submit control must stay available while
    // users scroll the PDF or expand the translation options.
    await p.setViewportSize({width:972,height:620});
    await p.getByRole('button',{name:/页码与输出/}).click();
    await p.getByRole('switch',{name:'提取术语'}).waitFor();
    await p.waitForTimeout(480);
    const panes=p.locator('[data-workspace-panes] > div').first();
    const optionsPane=p.locator('#translation-options');
    const submit=button('开始翻译');
    const submitBox=await submit.boundingBox();
    await optionsPane.evaluate(el=>el.scrollTop=el.scrollHeight);
    assert(await optionsPane.evaluate(el=>el.scrollTop>0));
    assert.equal(await panes.evaluate(el=>el.scrollTop),0);
    const optionsTop=await optionsPane.evaluate(el=>el.scrollTop);
    await panes.evaluate(el=>el.scrollTop=el.scrollHeight);
    assert(await panes.evaluate(el=>el.scrollTop>0));
    assert.equal(await optionsPane.evaluate(el=>el.scrollTop),optionsTop);
    assert.deepEqual(await submit.boundingBox(),submitBox);
    await button('打开导航').click();
    await p.waitForFunction(()=>document.querySelector('[data-page-scroll]')?.inert);
    await p.keyboard.press('Control+o');
    assert.equal(await p.evaluate(()=>window.browseCount),0);
    await p.keyboard.press('Escape');
    await p.waitForFunction(()=>!document.querySelector('[data-page-scroll]').inert);
    assert(await button('打开导航').evaluate(el=>document.activeElement===el));
    await p.keyboard.press('Control+o');
    assert.equal(await p.evaluate(()=>window.browseCount),1);
    await goto('模型渠道');
    await p.locator('[data-page-scroll]').evaluate(el=>el.scrollTop=el.scrollHeight);
    await p.waitForTimeout(220);
    const pinned=await button('保存渠道').boundingBox();
    const navBox=await p.locator('nav').boundingBox();
    assert(pinned.y>=navBox.y+navBox.height && pinned.y+pinned.height<=620,'channel save obscured');
    assert(await button('保存渠道').evaluate(el=>{
      const r=el.getBoundingClientRect();
      return el.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2));
    }),'channel save is behind a different layer');
    await p.screenshot({path:path.join(dest,'channel-footer.png')});
    await goto('任务队列');
    const pickerButton=button('选择显示列');
    await pickerButton.click();
    const picker=p.getByRole('dialog',{name:/显示列/});
    await picker.waitFor();
    const boxes=picker.getByRole('checkbox');
    for(let i=0;i<await boxes.count()-1;i++)await boxes.nth(i).uncheck();
    assert(await boxes.last().isDisabled());
    assert(await boxes.last().isChecked());
    await p.screenshot({path:path.join(dest,'column-picker.png')});
    await p.keyboard.press('Escape');
    await picker.waitFor({state:'hidden'});
    await p.waitForFunction(()=>document.activeElement.getAttribute('aria-label')==='选择显示列');
    await pickerButton.click();
    await picker.waitFor();
    await p.locator('h1').click();
    await picker.waitFor({state:'hidden'});
    await p.reload();
    await p.locator('h1').waitFor();
    const results = [];
    // Guard unsaved credentials and advanced edits. Reload after this scenario
    // so no simulated capabilities or draft state leak into the viewport tests.
    {
      const toggle = name => p.getByRole('switch',{name,exact:true});
      await goto('模型渠道');
      assert(await toggle('清除此渠道已存密钥').isDisabled());
      await p.evaluate(()=>window.settingsPatch({services:['OpenAICompatible','Google']}));
      const engine = p.getByLabel('翻译引擎',{exact:true});
      await engine.selectOption('Google');
      await button('继续编辑').click();
      assert.equal(await engine.inputValue(),'OpenAICompatible');
      assert.equal(await p.evaluate(()=>window.switchedService),undefined);
      await engine.selectOption('Google');
      await button('重置并切换').click();
      await p.waitForFunction(()=>window.switchedService==='Google');
      await goto('翻译工作台');
      await p.evaluate(()=>window.settingsPatch({canExtractTerms:false,enhanceCompatibility:true}));
      await p.getByRole('button',{name:/页码与输出/}).click();
      assert(await toggle('提取术语').isDisabled());
      assert.equal(await toggle('提取术语').getAttribute('aria-checked'),'false');
      assert(await toggle('译文在前').isDisabled());
      assert.equal(await toggle('译文在前').getAttribute('aria-checked'),'true');
      await button('配置提词引擎').click();
      const advanced = p.getByRole('dialog',{name:'高级翻译设置',exact:true});
      const termModel = advanced.locator('[name="term_model"]');
      await p.keyboard.press('Control+o');
      assert.equal(await p.evaluate(()=>window.browseCount),0);
      await advanced.waitFor();
      await p.keyboard.press('Control+o');
      assert.equal(await p.evaluate(()=>window.browseCount),0);
      await termModel.fill('draft-model');
      await p.waitForFunction(()=>window.advancedDirty===true);
      await advanced.locator('[name="term_service"]').selectOption('');
      await button('继续编辑').click();
      assert.equal(await termModel.inputValue(),'draft-model');
      await p.keyboard.press('Escape');
      await button('继续编辑').click();
      assert.equal(await termModel.inputValue(),'draft-model');
      await advanced.getByText('停用独立提词引擎并清除已保存的提词密钥').click();
      assert(await termModel.isDisabled());
      await button('保存高级设置').click();
      await advanced.waitFor({state:'hidden'});
      await p.waitForFunction(()=>window.advancedDirty===false);
      const saved = await p.evaluate(()=>window.advanced.settings);
      assert.equal(saved.term_service,'');
      assert.equal(saved.term_api_key,'');
      assert(!('term_model' in saved));
      await goto('设置');
      assert(await toggle('关闭富文本样式').isDisabled());
      assert.equal(await toggle('关闭富文本样式').getAttribute('aria-checked'),'true');
      await p.evaluate(()=>window.settingsPatch({enhanceCompatibility:false}));
      await p.locator('[aria-label="关闭富文本样式"][aria-checked=false]:enabled').waitFor();
      await p.reload();
      await p.locator('h1').waitFor();
    }
    await p.setViewportSize({ width: 768, height: 700 });
    await goto('模型渠道');
    // Simulate a field edit that the host received before a batched state update.
    await p.evaluate(() => { window.draftPending = true; });
    for (const choice of ['继续编辑','放弃并离开']) {
      const menu = button('打开导航');
      if (await menu.isVisible()) await menu.click();
      await p.getByRole('link', { name: '翻译工作台', exact: true }).click();
      const draft = p.getByRole('dialog', {name: '渠道修改尚未保存'});
      await draft.waitFor();
      await draft.getByRole('button', {name: choice}).click();
      await draft.waitFor({state: 'hidden'});
      assert.equal(await p.evaluate(() => window.draftPending), choice === '继续编辑');
      await p.getByRole('heading', {level: 1, name: choice === '继续编辑' ? '模型渠道' : '翻译工作台'}).waitFor();
    }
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
    // A patch must leave catalogs intact. A stale row id requests a new
    // snapshot instead of applying another document's progress.
    await p.evaluate(()=>window.changeProgress('a',39));
    await p.locator('[role=progressbar][aria-valuenow="39"]').waitFor();
    await p.evaluate(()=>window.changeProgress('changed',88));
    await p.locator('[role=progressbar][aria-valuenow="100"]').waitFor();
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
        if (index === 6 && width === 640) {
          await button('检查更新').waitFor();
          await p.evaluate(() => window.changeUpdates(false));
          await button('检查更新').waitFor({state: 'detached'});
          assert.equal(await p.getByText('启动时检查更新').count(), 0);
          await p.evaluate(() => window.changeUpdates(true));
          await button('检查更新').waitFor();
        }
        if (width < 900 && index === 0) {
          await button('翻译设置').click();
          assert(
            await p
              .locator('#translation-options')
              .evaluate(
                (el) => el.getBoundingClientRect().top < innerHeight && el === document.activeElement,
              ),
          );
          await p.locator('[data-page-scroll]').evaluate((el) => el.scrollTo(0, 0));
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
        if (title === '术语表') {
          await p.getByText('共 700000 条术语', { exact: true }).waitFor();
          await button('下一页').click();
          await p.getByText('结果 25', {exact:true}).waitFor();
          await p.getByLabel('跳至术语页').fill('28000');
          await button('跳转').click();
          await p.getByText('结果 699975', {exact:true}).waitFor();
          assert(await button('下一页').isDisabled());
          await p.getByLabel('搜索术语').fill('../?译文+#%');
          await button('搜索').click();
          await p.getByText('匹配 1 条术语', {exact:true}).waitFor();
          await p.getByText('../?译文+#%', {exact:true}).waitFor();
          if(width===640) {
            await button('删除').click();
            await button('确认删除').click();
            await p.getByRole('dialog').waitFor({state:'hidden'});
            assert.deepEqual(await p.evaluate(()=>window.deleted),{rowKey:'2-0'});
          }
          await button('清除搜索').click();
          await p.getByText('共 700000 条术语', {exact:true}).waitFor();
          assert(await button('上一页').isDisabled());
        }
        if (title === '任务队列') {
          assert(await p.getByText('工作进程峰值 450 MiB', {exact: true}).first().isVisible());
          assert(await p.getByText('用时 1 分 31 秒', {exact: true}).first().isVisible());
          assert(await p.getByText('复用 8 页版面', {exact: true}).first().isVisible());
          assert(await p.getByText(/有 1 页未识别扫描图像/).first().isVisible());
          assert(await p.getByText(/部分术语未能提取/).first().isVisible());
        }
        if (index === 6) {
          await button('高级翻译设置').click();
          const advanced = p.getByRole('dialog', {name:'高级翻译设置'});
          const secret = advanced.locator('[name="term_api_key"]');
          await secret.waitFor();
          assert.equal(await secret.inputValue(), '');
          await p.waitForTimeout(450);
          if (width===640 || width===1366) await p.screenshot({path:path.join(dest, width+'-advanced.png')});
          assert(await advanced.locator('form').evaluate(el=>el.scrollWidth<=el.clientWidth+2));
          const rpc = advanced.locator('[name="rpc_doclayout"]');
          assert.equal(await rpc.inputValue(),'https://layout.invalid/api');
          assert(await advanced.getByText(/留空本机排版，填写后会向该地址发送页面图片/).isVisible());
          await advanced.getByText('清空排版地址').click();
          assert.equal(await rpc.inputValue(),'');
          if (width>900) await rpc.fill('https://new-layout.invalid');
          await advanced.locator('[name="main.openai_compatible_enable_json_mode"]').selectOption('false');
          await advanced.locator('[name="term.openai_compatible_timeout"]').fill('35');
          await advanced.locator('[name="min_text_length"]').fill('12');
          await advanced.getByText('跳过公式偏移计算').click();
          await button('保存高级设置').click();
          await advanced.waitFor({state:'hidden',timeout:3000});
          const {channel:chosen,revision,settings} = await p.evaluate(()=>window.advanced);
          assert.equal(chosen,'1');
          assert.equal(revision,4);
          assert.equal(settings.min_text_length,12);
          assert.equal(settings.rpc_doclayout,width>900?'https://new-layout.invalid':'');
          assert.equal(settings.max_pages_per_part,null);
          assert(settings.skip_clean && settings.skip_formula_offset_calculation);
          assert.equal(settings.provider_options.openai_compatible_enable_json_mode,false);
          assert.equal(settings.term_provider_options.openai_compatible_timeout,35);
          assert(!('term_api_key' in settings));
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
      const modelButton = p.locator('[data-component="ModelPicker"] button').first();
      await modelButton.click();
      const list = p.getByRole('listbox');
      await list.waitFor();
      await p.waitForTimeout(400);
      assert(await list.evaluate((el) => el.scrollWidth <= el.clientWidth + 1), 'model list overflow');
      await p.screenshot({ path: path.join(dest, width + '-models.png') });
      if (width === 768) {
        const search = p.getByRole('combobox', { name: '搜索模型' });
        await search.fill('model 2');
        await p.waitForFunction(() => {
          const id = document.activeElement.getAttribute('aria-activedescendant');
          return id && !/\s/.test(id) && document.getElementById(id)?.textContent.includes('model 2');
        });
        await search.dispatchEvent('keydown', { key: 'Enter', isComposing: true });
        await p.keyboard.press('Tab');
        assert(await button('清空搜索').evaluate(el => el === document.activeElement));
        await p.keyboard.press('Enter');
        assert.equal(await search.inputValue(), '', 'clearing the query must not select a model');
        assert(await search.evaluate(el => el === document.activeElement));
      }
      await p.keyboard.press('Escape');
      await p.getByRole('dialog').waitFor({ state: 'hidden' });
      await p.waitForFunction(() => document.activeElement.closest('[data-component="ModelPicker"]'));
      if (width === 768) {
        await p.setViewportSize({ width: 640, height: 480 });
        await p.evaluate(() => window.settingsPatch({
          detectedModels: Array.from({length: 100}, (_, i) => 'model ' + i), model: 'model 92',
        }));
        await modelButton.click();
        await p.waitForFunction(() => {
          const list = document.querySelector('[role=listbox]');
          const row = list?.querySelector('[aria-selected=true]');
          if (!row?.textContent.includes('model 92')) return false;
          const r = row.getBoundingClientRect(), b = list.getBoundingClientRect();
          return r.top >= b.top - 1 && r.bottom <= b.bottom + 1 &&
            b.top >= document.querySelector('[data-page-scroll]').getBoundingClientRect().top &&
            b.bottom <= innerHeight;
        });
        await p.locator('[data-page-scroll]').evaluate(el => el.scrollTo(0, 0));
        await list.waitFor({ state: 'hidden' });
        assert.equal(await modelButton.getAttribute('aria-expanded'), 'false');
        await p.evaluate(() => window.replace({}));
        await p.setViewportSize({ width, height: 760 });
      }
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
    // Exercise real page components with deterministic desktop responses.
    await p.reload();
    await p.locator('h1').waitFor();
    await p.setViewportSize({width:1100,height:780});
    await p.evaluate(()=>{
      const base=window.review;
      const rows=Array.from({length:15},(_,i)=>({...base.tasks[0],id:'t'+i,filename:i?'Doc'+i+'.pdf':'Unique.pdf',
        status:'failed',statusLabel:'失败',error:'测试服务暂时不可用',progress:20,savedFiles:[]}));
      window.replace({tasks:rows,selectedTask:'t0',files:[{id:'A',filename:'待译资料.pdf',pages:23}],selectedFile:'A'});
    });
    await goto('任务队列');
    await button('下一页').click();
    const filter=p.getByPlaceholder('搜索文档、语言或状态');
    await filter.fill('Unique');
    await p.getByText('Unique.pdf',{exact:true}).first().waitFor();
    assert.match(await p.locator('main').innerText(),/1\/1/);
    await p.screenshot({path:path.join(dest,'filtered.png')});
    await filter.fill('');
    await button('下一页').click();
    await p.evaluate(()=>window.replace({tasks:window.review.tasks.slice(0,1)}));
    await p.getByText('Unique.pdf',{exact:true}).first().waitFor();
    await button('展开详情').first().click();
    await button('按原配置重试').dblclick();
    await p.waitForTimeout(550);
    assert.equal(await p.evaluate(()=>window.retries),1);
    await button('预览文档').click();
    await button('返回待译文档').waitFor();
    assert.equal(await button('开始翻译').count(),0);
    await p.screenshot({path:path.join(dest,'history.png')});
    await button('返回待译文档').click();
    await button('开始翻译').waitFor();
    assert(await button('开始翻译').isEnabled());
    await button('下一页').click();
    await button('重试预览').waitFor();
    await goto('任务队列');
    await goto('翻译工作台');
    await button('重试预览').waitFor();
    await button('下一页').click();
    await p.getByRole('img',{name:'PDF 第 3 页'}).waitFor();
    await p.getByLabel('预览页码').fill('1');
    await p.getByLabel('预览页码').press('Enter');
    await p.getByRole('img',{name:'PDF 第 1 页'}).waitFor();
    await p.evaluate(()=>window.replace({tasks:[{...window.review.tasks[0],status:'done',statusLabel:'部分保存',error:'',progress:100,
      unsavedKinds:['dual'],stagedFiles:[{kind:'dual',fullPath:'D:\\测试\\双语.pdf',filename:'双语.pdf'}],
      savedFiles:[{filename:'术语.csv',fullPath:'D:\\测试\\术语.csv',format:'术语文件'}]}]}));
    await goto('文档输出');
    const selected=p.locator('#selected-result');
    await selected.getByText('部分保存',{exact:true}).waitFor();
    await selected.getByText('暂存 · 双语对照',{exact:true}).waitFor();
    await selected.getByText('已保存 · 术语.csv',{exact:true}).waitFor();
    await p.screenshot({path:path.join(dest,'partial.png')});
    await goto('设置');
    const qps=p.getByLabel('每秒请求上限');
    for (const limit of [qps,p.getByLabel('翻译并发上限')]) {
      await limit.fill('000000019');
      await limit.blur();
      assert.equal(await limit.inputValue(),'000000019');
      assert.equal(await limit.getAttribute('aria-invalid'),'true');
      assert(await button('保存设置').isDisabled(),'cannot save an older value after a rejected paste');
      await limit.fill('2');
      assert(await button('保存设置').isEnabled());
    }
    await qps.fill('0');
    await button('保存设置').click();
    await p.locator('#issue-qps').waitFor();
    await p.waitForFunction(()=>document.activeElement.id==='field-qps');
    assert.equal(await p.getByText(/QPS 需为/).count(),1);
    await p.screenshot({path:path.join(dest,'field-feedback.png')});
    await qps.fill('2');
    await button('保存设置').click();
    await p.getByText('设置已保存。',{exact:true}).waitFor();
    assert.equal(await p.getByText(/QPS 需为/).count(),0);
    console.log('Search, history, preview recovery, retry, partial save and validation passed.');
    await require('./easyui-interactions.cjs')(p,goto,button);
    await require('./easyui-safety.cjs')(p,goto,button);
    await require('./easyui-reader-safety.cjs')(p);
    await require('./easyui-model-safety.cjs')(p,goto,button);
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
