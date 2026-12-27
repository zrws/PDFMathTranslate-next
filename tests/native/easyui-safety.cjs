'use strict';
// Extend the local WebView2 fixture in easyui-layout.cjs. Hold individual
// requests until the next click has been delivered, independent of CPU speed.
const assert = require('node:assert/strict');

module.exports = async function checkSafety(p, goto, button) {
  await p.setViewportSize({width:1100,height:780});
  await p.emulateMedia({reducedMotion:'reduce'});
  const fresh = async (hold, legacy=false) => {
    await p.reload();
    await p.locator('main[data-page=workbench]').waitFor();
    await p.evaluate(({hold,legacy}) => {
      const host=window.chrome.webview, post=host.postMessage.bind(host);
      const a={...window.review.tasks[0],filename:'First.pdf',channelName:'Test',
        articleTitle:'First',articleKey:'first',legacyWeb:legacy,hasSource:legacy,
        savedFiles:[{filename:'saved.pdf',fullPath:'D:\\saved.pdf',format:'dual'}]};
      const b={...a,id:'b',filename:'Second.pdf',articleTitle:'Second',articleKey:'second'};
      window.replace({tasks:[a,b],selectedTask:'a',glossaryTotal:1,
        glossaryRows:[{rowKey:'1-0',source:'Old term',target:'原词',file:'A.csv'}]});
      window.safetyRequests=[];
      window.holdRequest=hold;
      host.postMessage = message => {
        const {action,data}=message;
        const name=action==='command' ? data.name : action;
        window.safetyRequests.push({name,data});
        const deliver=()=>{
          if(action==='selectTask') window.replace({selectedTask:data.id});
          post(message);
        };
        if(name!==window.holdRequest || window.releaseRequest) return deliver();
        window.releaseRequest=deliver;
      };
    },{hold,legacy});
  };
  const holdNext = name => p.evaluate(name=>{window.holdRequest=name;},name);
  const commit = () => p.evaluate(()=>new Promise(resolve=>
    requestAnimationFrame(()=>requestAnimationFrame(()=>resolve()))));
  const release = async () => {
    await p.waitForFunction(()=>typeof window.releaseRequest==='function');
    await p.evaluate(()=>{
      window.holdRequest=undefined;
      window.releaseRequest();
      window.releaseRequest=undefined;
    });
    // Let React commit both the host state and any navigation scheduled by
    // the promise continuation before checking where the user ended up.
    await commit();
  };
  const requests = name => p.evaluate(name =>
    window.safetyRequests.filter(r=>r.name===name).map(r=>r.data),name);

  // A refresh may replace the row at index 0 without changing the search or page.
  await fresh();
  await goto('术语表');
  await button('删除').click();
  await p.getByRole('dialog').getByText(/Old term/).waitFor();
  await p.evaluate(()=>window.replace({
    glossaryRows:[{rowKey:'2-0',source:'New term',target:'新词',file:'B.csv'}],
  }));
  await button('确认删除').waitFor({state:'hidden'});
  assert.deepEqual(await requests('deleteGlossary'),[], 'refresh must close the old confirmation without deleting');
  await button('删除').click();
  await p.getByRole('dialog').getByText(/New term/).waitFor();
  await button('确认删除').click();
  assert.deepEqual((await requests('deleteGlossary')).map(d=>d.rowKey),['2-0']);

  // Preserve new input during a slow search and reset a stale jump target
  // even when both searches return the first page.
  await button('确认删除').waitFor({state:'hidden'});
  await p.evaluate(()=>window.replace({glossaryTotal:700000}));
  await p.getByText('共 700000 条术语',{exact:true}).waitFor();
  const search=p.getByLabel('搜索术语'), jump=p.getByLabel('跳至术语页');
  await jump.fill('1234');
  await holdNext('loadGlossary');
  await search.fill('alpha');
  await search.press('Enter');
  await p.getByText('正在检索…',{exact:true}).waitFor();
  await search.fill('beta');
  await release();
  await p.getByText('alpha',{exact:true}).first().waitFor();
  assert.equal(await search.inputValue(),'beta','a stale reply replaced the new search draft');
  assert.equal(await jump.inputValue(),'1');
  assert(await jump.evaluate(el=>el.validity.valid));
  await search.press('Enter');
  await p.getByText('beta',{exact:true}).first().waitFor();
  await button('清除搜索').click();
  await p.getByText('共 700000 条术语',{exact:true}).waitFor();
  assert.equal(await search.inputValue(),'');

  for(const [name,label] of [['loadGlossary','刷新'],['browseGlossary','导入术语表']]){
    const count=(await requests(name)).length;
    await holdNext(name);
    await button(label).dblclick();
    assert.equal((await requests(name)).length,count+1,'duplicate '+name);
    for(const action of ['刷新','导入术语表','搜索'])assert(await button(action).isDisabled());
    await release();
    assert(await button(label).isEnabled());
  }

  // Returning to the window uses the same refresh path as the five-second
  // timer. A slow call must finish before either trigger can issue another.
  await fresh('modelCalls');
  await p.evaluate(()=>window.replace({tasks:[{...window.review.tasks[0],status:'running',terminal:false}]}));
  await goto('调用记录');
  await p.waitForFunction(()=>typeof window.releaseRequest==='function');
  const foreground=()=>p.evaluate(()=>document.dispatchEvent(new Event('visibilitychange')));
  const callCount=async()=> (await requests('modelCalls')).length;
  await foreground();
  await commit();
  assert.equal(await callCount(),1,'refresh invalidated a pending call history response');
  await release();
  await button('查看调用').waitFor();
  await holdNext('modelCalls');
  await foreground();
  await p.waitForFunction(()=>typeof window.releaseRequest==='function');
  await p.evaluate(()=>window.replace({tasks:[{...window.review.tasks[0],status:'done',terminal:true}]}));
  await commit();
  assert.equal(await callCount(),2,'task completion must wait for the current request');
  await release();
  await p.waitForFunction(()=>window.safetyRequests.filter(r=>r.name==='modelCalls').length===3);
  await foreground();
  await commit();
  assert.equal(await callCount(),3,'polling continued after the final refresh');

  for (const [action,label,destination] of [
    ['previewTask','预览文档','模型渠道'],
    ['selectTask','查看结果与另存','术语表'],
    ['loadTaskSource','按当前设置载入原文','模型渠道'],
  ]) {
    await fresh(action,action==='loadTaskSource');
    await goto('任务队列');
    await button('展开详情').first().click();
    await button(label).click();
    await goto(destination);
    await release();
    assert.equal(await p.locator('h1').innerText(),destination,action+' stole navigation from the newer click');
  }

  // While B is being selected, A's export button must not submit B by accident.
  await fresh('selectTask');
  await goto('文档输出');
  const save=button('保存选中结果');
  const more=p.getByRole('button',{name:/另存一份/});
  await more.click();
  await save.waitFor();
  assert(await save.isEnabled());
  await p.getByRole('button',{name:/Second/}).first().click();
  await button('查看版本').last().click();
  assert.deepEqual((await requests('selectTask')).map(d=>d.id),['b']);
  assert(!await save.isVisible() || await save.isDisabled() || await save.evaluate(el=>!!el.closest('[inert]')),
    'export is still active while the selected task is changing');
  assert.deepEqual(await requests('export'),[]);
  await release();
  await p.locator('#selected-result h2').filter({hasText:'Second.pdf'}).waitFor();
  if(!await save.isVisible()) await more.click();
  await holdNext('export');
  await save.click();
  const exports=await requests('export');
  assert.equal(exports.length,1);
  assert.equal(exports[0].id,'b','export must identify the visible task');

  // Navigating away unmounts the save button, but the host is still writing B.
  const saving=button('正在保存…');
  await saving.waitFor();
  await goto('任务队列');
  await goto('文档输出');
  await p.locator('#selected-result h2').filter({hasText:'Second.pdf'}).waitFor();
  await more.click();
  await saving.waitFor();
  assert(await saving.isDisabled(),'returning to results allowed a duplicate export');
  await release();
  await save.waitFor();
  assert(await save.isEnabled(),'a completed export left the save button locked');
  assert.deepEqual(await requests('export'),exports);
  console.log('Glossary, call history, delayed task navigation and export protection passed.');
};
