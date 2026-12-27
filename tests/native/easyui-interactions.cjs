'use strict';
// Runs against the desktop message fixture in easyui-layout.cjs. No network, API
// credentials or native provider are needed. Keep these distinct from live UIA.
const assert = require('node:assert/strict');

module.exports = async function checkInteractions(p, goto, button) {
  await p.setViewportSize({width: 972, height: 620});
  await p.reload();
  await p.locator('main[data-page=workbench]').waitFor();
  const replace = patch => p.evaluate(patch => window.replace(patch), patch);
  const patchTask = patch => p.evaluate(patch => {
    window.replace({tasks: [{...window.review.tasks[0], ...patch}]});
  }, patch);
  const previews = () => p.evaluate(() => window.previewCount);
  const img = n => p.getByRole('img', {name: 'PDF 第 ' + n + ' 页', exact: true});
  const visible = locator => locator.evaluate(el => {
    const b = el.getBoundingClientRect();
    return b.y >= 0 && b.bottom <= innerHeight && el.contains(document.elementFromPoint(b.x+b.width/2, b.y+b.height/2));
  });
  await img(1).waitFor();
  await p.emulateMedia({reducedMotion: 'no-preference'});
  await replace({reduceMotion:false});
  await p.locator('html:not([data-reduce-motion]) [data-motion=standard]').waitFor();
  await p.emulateMedia({reducedMotion: 'reduce'});
  await p.locator('html[data-reduce-motion] [data-motion=reduced]').waitFor();
  await p.emulateMedia({reducedMotion:'no-preference'});
  await p.locator('[data-motion=standard]').waitFor();
  const accordion = p.getByRole('button', {name: /页码与输出/});
  await accordion.click();
  await p.getByRole('switch', {name: '全部页面'}).waitFor();
  await accordion.press('Enter');
  await p.keyboard.press('Tab');
  assert(await p.evaluate(() => document.activeElement.textContent.includes('保存位置')), 'tab entered a closing panel');
  await replace({reduceMotion: true});
  await p.locator('[data-motion=reduced]').waitFor();
  assert.equal(await p.locator('[data-drop-zone]').evaluate(el => getComputedStyle(el).transitionDuration), '0s');

  // A repeated preview action may bring the reader into view, never issue
  // another request for the same selection. Background jobs use their own id.
  const count=await previews();
  await button('预览 第二篇.pdf').click();
  await img(1).waitFor();
  await p.waitForFunction(() => document.activeElement.matches('.reading-surface'));
  assert(await visible(button('下一页')));
  await button('预览 第二篇.pdf').click();
  await button('专注预览').click();
  const dialog = p.getByRole('dialog', {name:'专注预览'});
  await dialog.waitFor();
  await p.waitForFunction(() => document.activeElement.matches('.reading-surface'));
  assert.equal(await previews(),count+1);
  assert.equal(await p.locator('.reading-surface img').count(),1);
  await p.keyboard.press('Control+o');
  assert.equal(await p.evaluate(()=>window.browseCount),0);
  await p.keyboard.press('ArrowRight');
  await button('重试预览').waitFor();
  await p.keyboard.press('ArrowRight');
  await img(3).waitFor();
  await p.getByLabel('预览页码').press('ArrowLeft');
  assert(await img(3).isVisible(), 'caret navigation changed the document page');
  await button('适合宽度').click();
  await button('适合整页').waitFor();
  await p.keyboard.press('Escape');
  await dialog.waitFor({state:'hidden'});
  await p.waitForFunction(() => document.activeElement.getAttribute('aria-label')==='专注预览');
  assert.equal(await previews(),count+3);
  await replace({ready:false});
  await img(3).waitFor({state:'detached'});
  await replace({ready:true});
  await img(3).waitFor();
  assert.equal(await previews(),count+4,'service recovery should read the visible page once');

  // Mixing mouse and keyboard must still work when an edge button disables
  // itself or when a retry unmounts. Check both the inline and modal readers.
  const pageNumber = p.getByLabel('预览页码');
  for (const expanded of [false, true]) {
    if (expanded) {
      await button('专注预览').click();
      await dialog.waitFor();
    }
    await pageNumber.fill('22');
    await pageNumber.press('Enter');
    await img(22).waitFor();
    await button('下一页').click();
    await img(23).waitFor();
    assert(await button('下一页').isDisabled());
    await p.keyboard.press('ArrowLeft');
    await img(22).waitFor();
    await pageNumber.fill('2');
    await pageNumber.press('Enter');
    await button('重试预览').waitFor();
    await button('上一页').click();
    await img(1).waitFor();
    assert(await button('上一页').isDisabled());
    await p.keyboard.press('ArrowRight');
    await button('重试预览').click();
    await button('重试预览').waitFor();
    await p.keyboard.press('ArrowRight');
    await img(3).waitFor();
    if (expanded) {
      await p.keyboard.press('Escape');
      await dialog.waitFor({state:'hidden'});
    }
  }

  await patchTask({status:'running',terminal:false,statusLabel:'翻译中',progress:36,phase:'running'});
  await button('取消任务').click();
  assert.equal(await p.evaluate(()=>window.cancelledTask),'a');
  await patchTask({cancelling:true,statusLabel:'正在取消'});
  await p.getByText('正在取消',{exact:true}).waitFor();
  assert.equal(await button('取消任务').count(),0);
  assert(await img(3).isVisible());
  await patchTask({status:'done',cancelling:false,terminal:true,statusLabel:'已保存',progress:null});
  await p.locator('[aria-label="翻译进度"][aria-valuenow="100"]').waitFor();

  await replace({files:[],selectedFile:null,tasks:[],selectedTask:null,importBusy:false,canSubmit:false});
  const drop=p.locator('[data-drop-zone=standard]');
  const dataTransfer=await p.evaluateHandle(()=>{
    const dt=new DataTransfer();
    dt.items.add(new File(['sample'],'测试.pdf',{type:'application/pdf'}));
    return dt;
  });
  await drop.dispatchEvent('dragover',{dataTransfer});
  await p.locator('[data-dragging]').waitFor();
  assert.match(await drop.innerText(),/松开即可添加 PDF/);
  await drop.dispatchEvent('dragleave',{dataTransfer});
  await p.locator('[data-dragging]').waitFor({state:'detached'});
  await dataTransfer.dispose();
  await replace({importBusy:true,importDone:2,importTotal:8});
  await p.locator('[aria-label="导入进度"][aria-valuenow="25"]').waitFor();
  await replace({importTotal:0});
  await p.locator('[aria-label="导入进度"][data-indeterminate]').waitFor();
  const files=Array.from({length:500},(_,i)=>({id:String(i+1),filename:'光谱研究 '+(i+1)+'.pdf',pages:i+1,bytes:180261}));
  await replace({files,selectedFile:'1',submitLabel:'翻译全部 500 份',canSubmit:true,importBusy:false});
  const search=p.getByLabel('搜索待译文件');
  const rows=p.locator('[aria-label="待译文件列表"] li');
  await button('预览 光谱研究 1.pdf').waitFor();
  assert((await rows.count())<=15,'rendered a list larger than the visible range plus buffer');
  await button('预览 光谱研究 1.pdf').press('End');
  await p.waitForFunction(()=>document.activeElement.getAttribute('aria-label')==='预览 光谱研究 500.pdf');
  await p.locator('[aria-posinset="500"][aria-setsize="500"]').waitFor();
  await p.keyboard.press('Home');
  await p.waitForFunction(()=>document.activeElement.getAttribute('aria-label')==='预览 光谱研究 1.pdf');
  await p.keyboard.press('Tab');
  assert.equal(await p.evaluate(()=>document.activeElement.getAttribute('aria-label')),'移除 光谱研究 1.pdf');
  await p.keyboard.press('Tab');
  assert(!await p.evaluate(()=>document.activeElement.closest('.pending-list')!==null),'Tab trapped in list');
  await search.fill('研究 388.PDF');
  await p.getByText(/匹配 1 份，提交时仍翻译全部 500 份/).waitFor();
  await search.press('Enter');
  await p.locator('[aria-label="预览 光谱研究 388.pdf"][aria-pressed="true"]').waitFor();
  assert(await button('翻译全部 500 份').isEnabled());
  await button('清空').click();
  await button('确认清空').waitFor();
  await p.keyboard.press('Escape');
  await p.getByRole('dialog').waitFor({state:'hidden'});
  await search.press('Escape');
  await p.locator('[aria-posinset="388"][aria-setsize="500"]').waitFor();
  assert(await visible(button('预览 光谱研究 388.pdf')));
  assert((await rows.count())<=15);
  await replace({files:files.slice(0,1),selectedFile:'1'});
  await button('预览 光谱研究 1.pdf').waitFor();
  assert.equal(await rows.count(),1);
  assert.equal(await search.count(),0);
  console.log('500-file list, scrolling, keyboard jumps, search, selection and clear guard passed.');
  await p.setViewportSize({width:640,height:480});
  await goto('模型渠道');
  await p.evaluate(()=>{
    window.saveFailure='请先填写正确的 API 地址。';
    const area=document.querySelector('[data-page-scroll]');
    area.scrollTop=area.scrollHeight;
  });
  const save=await button('保存渠道').boundingBox();
  await p.mouse.click(save.x+save.width/2, save.y+save.height/2);
  const problem=p.getByText('请先填写正确的 API 地址。',{exact:true});
  await problem.waitFor();
  assert(await visible(problem),'save failure hidden above the current viewport');
  await p.getByLabel('API 地址',{exact:true}).fill('https://example.org/v1/corrected');
  await problem.waitFor({state:'hidden'});
  console.log('Motion settings, focus, preview recovery, cancellation, import progress and sticky errors passed.');
};
