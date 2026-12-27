'use strict';
const http = require('node:http');
const assert = require('node:assert/strict');

const channel = '本机光谱实验', modelId = 'test-model', key = 'fixture-local';
const translation = '本研究给出了光谱成像的数值实验。';
const usage = { prompt_tokens: 12, completion_tokens: 16, total_tokens: 28 };

async function serve() {
  const calls = { discovery: 0, test: 0, terms: 0, body: 0, hints: 0, errors: 0 };
  const server = http.createServer(async (req, res) => {
    const send = (status, data) => {
      if (status !== 200) calls.errors++;
      res.writeHead(status, { 'Content-Type': 'application/json; charset=utf-8' });
      res.end(JSON.stringify(data));
    };
    if (req.headers.authorization !== 'Bearer ' + key) return send(401, {});
    if (req.method === 'GET' && req.url === '/v1/models') {
      calls.discovery++;
      return send(200, { object: 'list', data: [{ id: modelId, object: 'model' }] });
    }
    if (req.method !== 'POST' || req.url !== '/v1/chat/completions') return send(404, {});
    try {
      req.setEncoding('utf8');
      let data = '';
      for await (const part of req) {
        data += part;
        if (data.length > 262144) return send(413, {});
      }
      const { model, messages } = JSON.parse(data);
      if (model !== modelId) return send(400, {});
      const prompt = messages.at(-1).content;
      let content;
      if (prompt === 'Please reply only OK.') {
        calls.test++;
        content = 'OK';
      } else {
        if (!/numerical\s+experiment/i.test(prompt)) return send(400, {});
        if (prompt.includes('expert multilingual terminologist')) {
          calls.terms++;
          content = JSON.stringify([{ src: 'spectral imaging', tgt: '光谱成像' }]);
        } else {
          calls.body++;
          if (prompt.includes('光谱成像')) calls.hints++;
          const marker = '## Here is the input:';
          const translate = text => text.split(/(\{v\d+\}|<\/?(?:style|s\d+)[^>]*>)/)
            .map((s, i) => i % 2 || !s.trim() ? s : translation).join('');
          content = prompt.includes(marker)
            ? JSON.stringify(JSON.parse(prompt.split(marker).at(-1)).map(({id, input}) => ({id, output: translate(input)})))
            : translation;
        }
      }
      send(200, { id: 'local', object: 'chat.completion', model, usage,
        choices: [{ index: 0, message: { role: 'assistant', content }, finish_reason: 'stop' }] });
    } catch { send(400, {}); }
  });
  await new Promise((resolve, reject) => server.once('error', reject).listen(0, '127.0.0.1', resolve));
  const close = () => new Promise(resolve => { server.close(resolve); server.closeAllConnections?.(); });
  return { port: server.address().port, calls, close };
}

async function exercise(page, model, fixture) {
  const long = { timeout: 480000 };
  page.setDefaultTimeout(120000);
  const main = page.locator('main');
  const button = name => page.getByRole('button', { name, exact: true });
  const label = name => page.getByLabel(name, { exact: true });
  const shot = name => fixture.shot?.(page, name);
  const go = async name => {
    if (await button('打开导航').isVisible()) await button('打开导航').click();
    await page.getByRole('link', { name, exact: true }).click();
    await page.getByRole('heading', { name, level: 1, exact: true }).waitFor();
  };
  const preview = async () => {
    const img = page.getByRole('img', { name: 'PDF 第 1 页' });
    await img.waitFor(long);
    await img.scrollIntoViewIfNeeded();
    const size = await img.evaluate(async el => {
      await el.decode();
      return [el.naturalWidth, el.naturalHeight, el.src.startsWith('data:image/png;base64,') ? el.src.length : 0];
    });
    assert(size.every(n => n > 100), 'missing rendered page');
    return size;
  };
  await main.locator('h1').waitFor();
  await go('模型渠道');
  await button('新建').click();
  await main.getByText('新建渠道，保存后可在列表中恢复。').waitFor();
  await label('渠道名称').fill(channel);
  await label('API 地址').fill('http://127.0.0.1:' + model.port + '/v1');
  await label('API 密钥').fill(key);
  await button('探测模型').click();
  await main.locator('[data-component="ModelPicker"] button').first().waitFor();
  assert.equal(await label('手动输入模型 ID').inputValue(), modelId);
  await button('测试渠道').click();
  await main.getByText(/渠道与所选模型测试成功/).waitFor();
  if (fixture.guardDraft) {
    const draft = label('手动输入模型 ID');
    await draft.fill('another-model');
    await main.getByText(/连接配置已更改，请重新测试渠道/).waitFor();
    assert.equal(await main.getByText(/渠道与所选模型测试成功/).count(), 0);
    await shot('changed-model');
    await draft.fill(modelId);
  }
  await button('保存渠道').click();
  await button(channel).waitFor();
  assert.equal(await label('API 密钥').inputValue(), '');
  if (fixture.guardDraft) {
    const clear = page.getByRole('switch',{name:'清除此渠道已存密钥'});
    await label('API 密钥').fill(key);
    await clear.click();
    await main.locator('input[aria-label="API 密钥"]:disabled').waitFor();
    assert.equal(await label('API 密钥').inputValue(), '');
    await clear.click();
    await main.locator('input[aria-label="API 密钥"]:enabled').waitFor();
    assert.equal(await label('API 密钥').inputValue(), '');
  }
  await button('切换到此渠道').click();
  await button(channel).locator('[aria-label="默认渠道"]').waitFor();
  await main.getByText('当前使用', {exact: true}).waitFor();
  await shot('channel');

  if (fixture.guardDraft) {
    const before = {...model.calls};
    const draft = label('手动输入模型 ID');
    assert(await page.getByRole('switch',{name:'清除此渠道已存密钥'}).isDisabled());
    await main.getByText(/请先切换到其他可用渠道/).waitFor();
    await draft.fill('unsaved-model');
    await button(channel).click();
    assert.equal(await draft.inputValue(), 'unsaved-model');
    for (const name of ['新建','原有配置']) {
      await button(name).click();
      await page.getByText('渠道修改尚未保存',{exact:true}).waitFor();
      await button('继续编辑').click();
      assert.equal(await draft.inputValue(), 'unsaved-model');
    }
    const tryLeave = async () => {
      if (await button('打开导航').isVisible()) await button('打开导航').click();
      await page.getByRole('link', { name: '翻译工作台', exact: true }).click();
      await page.getByText('渠道修改尚未保存', {exact: true}).waitFor();
    };
    await tryLeave();
    await shot('draft');
    await button('继续编辑').click();
    assert.equal(await draft.inputValue(), 'unsaved-model');
    assert.equal(await page.locator('a[aria-current=page]:visible').innerText(), '模型渠道');
    await tryLeave();
    await button('放弃并离开').click();
    await page.getByRole('heading', {name: '翻译工作台', level: 1, exact: true}).waitFor();
    assert.deepEqual(model.calls, before);
    await go('模型渠道');
    assert.equal(await draft.inputValue(), modelId);
    await go('设置');
    const qps = label('每秒请求上限');
    const original = await qps.inputValue();
    await qps.fill(original === '3' ? '5' : '3');
    await button('还原这几项').waitFor();
    await go('翻译工作台');
    await button('前往设置').click();
    await button('还原这几项').click();
    await button('还原这几项').waitFor({state:'hidden'});
    // The controlled input synchronises in an effect after the warning unmounts.
    await page.waitForFunction(value =>
      document.querySelector('input[aria-label="每秒请求上限"]')?.value === value, original, {timeout:5000});
    assert.equal(await qps.inputValue(), original);
    assert.deepEqual(model.calls, before);
  }
  await go('翻译工作台');
  const options = main.locator('#translation-options');
  await options.getByText(channel, {exact: true}).waitFor();
  await options.getByText(modelId, {exact: true}).waitFor();
  await options.getByRole('button', {name: /页码与输出/}).click();
  const terms = page.getByRole('switch', { name: '提取术语' });
  await terms.waitFor();
  if (!(await terms.isChecked())) await terms.click();
  await options.locator('[aria-label="提取术语"][aria-checked=true]').waitFor();
  await label('导入 PDF').setInputFiles(fixture.filePath || { name: fixture.name, mimeType: 'application/pdf', buffer: fixture.data });
  await button('预览 ' + fixture.name).waitFor(long);
  const source = await preview();
  await shot('source');
  await button('专注预览').click();
  const focus=page.getByRole('dialog',{name:'专注预览'});
  await focus.waitFor();
  await button('适合宽度').click();
  assert.deepEqual(await preview(),source);
  await shot('focus-reading');
  await button('适合整页').click();
  await page.keyboard.press('Escape');
  await focus.waitFor({state:'hidden'});
  await page.waitForFunction(()=>document.activeElement.getAttribute('aria-label')==='专注预览');
  const dual=options.getByRole('switch',{name:'双语对照',exact:true});
  const mono=options.getByRole('switch',{name:'仅译文',exact:true});
  for(const sw of [dual,mono]){
    if(await sw.isChecked())await sw.click();
    await options.locator('[aria-label="'+await sw.getAttribute('aria-label')+'"][aria-checked=false]').waitFor();
  }
  await button('恢复双语对照').waitFor();
  assert(await button('开始翻译').isDisabled());
  await shot('output-required');
  await button('恢复双语对照').click();
  await options.locator('[aria-label="双语对照"][aria-checked=true]').waitFor();
  await mono.click();
  await options.locator('[aria-label="仅译文"][aria-checked=true]').waitFor();
  await button('开始翻译').click(long);
  await button('任务队列').click(long);
  await main.getByText(fixture.name, {exact: true}).waitFor(long);
  await button('展开详情').click();
  const detail = main.locator('[data-task-id]');
  // The terminal stage and the badge can both show 已保存.
  const status = detail.getByText(/^(已保存|保存未完成|已取消|失败)$/).first();
  await status.waitFor(long);
  assert.equal(await status.innerText(), '已保存');
  await detail.locator('[role=progressbar][aria-valuenow="100"]').waitFor();
  const stats = detail.locator('[aria-label="本次翻译用量"]');
  await stats.locator('[title="正文 28 · 术语 28"]').filter({hasText: '56 Token'}).waitFor();
  const peakMiB = Number(/峰值 (\d+) MiB/.exec(await stats.innerText())?.[1]) || null;
  assert.deepEqual(model.calls, { discovery: 1, test: 1, terms: 1, body: 1, hints: 1, errors: 0 });
  await shot('queue');

  await button('预览文档').click();
  const translated = page.getByRole('switch', {name: '译文', exact: true});
  await translated.waitFor();
  await translated.click();
  await page.waitForFunction(length => {
    const img = document.querySelector('img[alt="PDF 第 1 页"]');
    return img && img.complete && img.naturalWidth && img.src.length !== length;
  }, source[2], long);
  const output = await preview();
  assert(await translated.isChecked());
  await shot('preview');

  await go('任务队列');
  await button('展开详情').click();
  await button('查看调用记录').click();
  for (const kind of ['术语提取', '文档翻译']) await main.getByText(kind, {exact: true}).waitFor();
  await main.getByText('成功', {exact: true}).nth(1).waitFor();
  for (let i = 0; i < 2; i++) await button('展开详情').first().click();
  await main.getByText(/输入 Token 12\s+输出 Token 16/).nth(1).waitFor();
  await shot('calls');

  await go('文档输出');
  const result = main.locator('#selected-result');
  await result.getByRole('heading', {name: fixture.name, exact: true}).waitFor();
  await result.getByText('已保存', {exact: true}).waitFor();
  await result.getByText(channel, {exact: false}).waitFor();
  const files = result.locator('strong');
  const pdf = await files.filter({hasText: /^已保存 · .*\.pdf$/i}).count();
  const csv = await files.filter({hasText: /^已保存 · .*\.csv$/i}).count();
  assert.deepEqual({pdf, csv}, {pdf: 2, csv: 1});
  assert.equal(await result.getByText(/未能提取|无法放入原位置/).count(), 0);
  await shot('output');
  await go('翻译工作台');
  await label('导入 PDF').setInputFiles(fixture.secondPath || { name: fixture.name, mimeType: 'application/pdf', buffer: fixture.data });
  const pendingName = fixture.secondPath?'另一份.pdf':fixture.name;
  await button('预览 ' + pendingName).waitFor(long);
  await go('任务队列');
  await button('展开详情').click();
  await button('预览文档').click();
  await button('返回待译文档').waitFor();
  assert.equal(await button('开始翻译').count(),0);
  await shot('history-safe');
  await button('返回待译文档').click();
  await button('开始翻译').waitFor();
  assert.equal(await button('预览 '+pendingName).getAttribute('aria-pressed'),'true');
  assert(await button('开始翻译').isEnabled());
  if(fixture.filePath){
    await go('设置');
    const qps=label('每秒请求上限');
    await qps.fill('0');
    await button('保存设置').click();
    await page.locator('#issue-qps').waitFor();
    assert.equal(await page.getByText(/QPS 需为/).count(),1);
    await page.waitForFunction(()=>document.activeElement.id==='field-qps');
    await qps.fill('2');
    await button('保存设置').click();
    await main.getByText('设置已保存。',{exact:true}).waitFor();
    assert.equal(await page.getByText(/QPS 需为/).count(),0);
    await shot('settings-saved');
  }
  if (fixture.guardDraft) {
    if(!fixture.filePath)await page.setViewportSize({width:640,height:480});
    await go('术语表');
    await label('搜索术语').waitFor();
    await shot('glossary-small');
    await button('切换深色').click();
    await page.locator('html.dark').waitFor({state:'attached'});
    await go('设置');
    const contribution = main.getByRole('heading', {name:'我们的贡献', exact:true});
    await contribution.scrollIntoViewIfNeeded();
    await main.getByText('zrws / PDFMathTranslate-next · Windows Rust 桌面版',{exact:true}).waitFor();
    await shot('contribution-small');
    const credits = main.getByText('开源与致谢',{exact:true});
    await credits.scrollIntoViewIfNeeded();
    await shot('credits-small');
    await button('切换浅色').click();
    await page.locator('html.dark').waitFor({state:'detached'});
    await go('模型渠道');
    await label('手动输入模型 ID').fill('discard-me');
    await button('原有配置').click();
    await button('放弃并切换').click();
    await main.getByText(/正在编辑「原有配置」/).waitFor();
    await label('渠道名称').fill('discard-this-name');
    await button('新建').click();
    await button('放弃并新建').click();
    await main.getByText('新建渠道，保存后可在列表中恢复。').waitFor();
    assert.equal(await label('手动输入模型 ID').inputValue(), '');
    assert.equal(await label('API 密钥').inputValue(), '');
    assert.equal(await main.locator('[aria-label="默认渠道"]').count(), 1);
  }
  return { activeChannel: true, source: source.slice(0, 2), output: output.slice(0, 2),
    pdf, csv, calls: {...model.calls}, mainTokens: 28, termTokens: 28, peakMiB };
}

function sourcePdf() {
  const paragraph = "This study provides a numerical experiment for spectral imaging.";
  const body = "BT /F1 12 Tf 54 700 Td (" + paragraph + ") Tj ET\n";
  const objects = [
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
    "<< /Type /Page /MediaBox [0 0 612 792] /Parent 2 0 R /Contents 4 0 R " +
      "/Resources << /Font << /F1 5 0 R >> >> >>",
    "<< /Length " + body.length + " >>\nstream\n" + body + "endstream",
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
  ];
  const offsets = [];
  let pdf = "%PDF-1.7\n";
  for (const object of objects) {
    offsets.push(pdf.length);
    pdf += offsets.length + " 0 obj\n" + object + "\nendobj\n";
  }
  const xref = pdf.length;
  pdf += "xref\n0 6\n0000000000 65535 f \n";
  for (const n of offsets) pdf += String(n).padStart(10, "0") + " 00000 n \n";
  return Buffer.from(pdf + "trailer\n<< /Root 1 0 R /Size 6 >>\nstartxref\n" + xref + "\n%%EOF\n");
}

module.exports = {serve, exercise, sourcePdf};
