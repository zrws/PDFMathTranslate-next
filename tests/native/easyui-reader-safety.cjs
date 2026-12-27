'use strict';
const assert = require('node:assert/strict');

// Use the existing simulated WebView2 host from easyui-layout.cjs.
module.exports = async function testReaderSafety(p) {
  const button = name => p.getByRole('button', {name, exact:true});
  const surface = p.locator('.reading-surface');
  const search = p.getByLabel('搜索待译文件');
  const checkShell = async () => {
    assert(await p.evaluate(() => {
      const nav = document.querySelector('nav').getBoundingClientRect();
      return document.documentElement.scrollHeight === innerHeight && window.scrollY === 0 &&
        nav.top >= 0 && nav.bottom <= innerHeight;
    }), 'Only the workspace should scroll, not the Windows title bar');
  };

  await p.setViewportSize({width:840, height:600});
  await p.reload();
  await p.locator('main[data-page=workbench]').waitFor();
  await p.evaluate(() => {
    const files = Array.from({length:8}, (_, i) => ({
      id:'r' + i, filename:'论文' + (i + 1) + '.pdf', pages:23, bytes:1234,
    }));
    window.replace({files, selectedFile:files[0].id, selectedTask:null});
  });
  await search.waitFor();
  await surface.locator('img').waitFor();
  await checkShell();
  await button('翻译设置').click();
  await checkShell();
  await button('预览 论文1.pdf').click();
  await p.waitForFunction(() => document.activeElement.matches('.reading-surface'));
  await button('返回翻译设置').click();
  await checkShell();

  // Crossing the seven-row threshold must not unmount a focused filter.
  await search.fill('论文7');
  await button('移除 论文7.pdf').click();
  await p.evaluate(() => window.replace({files:window.review.files.filter(f => f.id !== 'r6')}));
  await p.waitForFunction(() => document.activeElement.getAttribute('aria-label') === '搜索待译文件');
  await p.keyboard.press('Escape');
  await button('预览 论文1.pdf').waitFor();
  assert(await search.evaluate(el => document.activeElement === el && el.value === ''));
  await p.keyboard.press('Tab');
  assert(await button('预览 论文1.pdf').evaluate(el => document.activeElement === el));

  // Let a selection reply arrive while the user is already typing elsewhere.
  await p.evaluate(() => {
    const bridge = window.chrome.webview;
    const send = bridge.postMessage;
    bridge.postMessage = message => {
      if (message.action !== 'selectFile') return send(message);
      bridge.postMessage = send;
      window.finishSelection = () => send(message);
    };
  });
  await button('预览 论文2.pdf').click();
  await search.fill('论');
  await p.evaluate(() => window.finishSelection());
  await p.locator('[aria-label="预览 论文2.pdf"][aria-pressed="true"]').waitFor();
  await p.keyboard.type('88');
  assert.equal(await search.inputValue(), '论88');
  await search.press('Escape');
  await p.evaluate(() => window.replace({files:window.review.files.slice(0,2)}));
  await search.fill('论文1');
  await button('移除 论文1.pdf').click();
  await p.evaluate(() => window.replace({files:window.review.files.filter(f => f.id === 'r1')}));
  await p.waitForFunction(() => document.activeElement.getAttribute('aria-label') === '搜索待译文件');
  await p.keyboard.press('Escape');
  await search.waitFor({state:'detached'});
  await p.waitForFunction(() => document.activeElement.getAttribute('aria-label') === '预览 论文2.pdf');
  await button('移除 论文2.pdf').click();
  await p.evaluate(() => window.replace({files:[], selectedFile:null}));
  await p.waitForFunction(() => document.activeElement.matches('[data-drop-zone]'));

  // Fit width and focus mode have different scroll ranges. Test both
  // directions, page changes, and independent positions for the two PDFs.
  await p.setViewportSize({width:1280, height:780});
  await p.evaluate(() => window.replace({files:[], selectedFile:null, selectedTask:window.review.tasks[0].id}));
  const output = p.getByRole('switch', {name:'译文', exact:true});
  await output.waitFor();
  await surface.locator('img').waitFor();
  const checkProgress = fraction => p.waitForFunction(expected => {
    const el = document.querySelector('.reading-surface[data-wide=true]');
    if (!el?.querySelector('img')?.naturalWidth) return false;
    const range = el.scrollHeight - el.clientHeight;
    return range > 0 && Math.abs(el.scrollTop / range - expected) < 0.015;
  }, fraction);
  const scroll = async fraction => {
    await surface.evaluate((el, fraction) => {
      el.scrollTop = fraction * (el.scrollHeight - el.clientHeight);
    }, fraction);
    await checkProgress(fraction);
  };
  const reads = await p.evaluate(() => window.previewCount);
  await button('适合宽度').click();
  await checkProgress(0);
  await scroll(0.35);
  await button('专注预览').click();
  const dialog = p.getByRole('dialog', {name:'专注预览'});
  await dialog.waitFor();
  await checkProgress(0.35);
  await scroll(0.8);
  await p.keyboard.press('Escape');
  await dialog.waitFor({state:'hidden'});
  await checkProgress(0.8);
  await button('适合整页').click();
  assert.equal(await surface.evaluate(el => el.scrollTop), 0);
  await button('适合宽度').click();
  await checkProgress(0.8);
  assert.equal(await p.evaluate(() => window.previewCount), reads);
  await output.click();
  await checkProgress(0);
  await scroll(0.2);
  await output.click();
  await checkProgress(0.8);
  const page = p.getByLabel('预览页码');
  await page.fill('3');
  await page.press('Enter');
  await p.getByRole('img', {name:'PDF 第 3 页'}).waitFor();
  await checkProgress(0);
  await output.click();
  await checkProgress(0.2);
  console.log('Narrow window navigation, pending document focus and reading position passed.');
};
