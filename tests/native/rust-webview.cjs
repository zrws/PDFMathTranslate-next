// Windows only. Exercise a staged desktop build on an isolated test runner.
// node tests/native/rust-webview.cjs PATH_TO_APP FRESH_TEST_DIRECTORY
// Uses the actual WebView2 bridge. The only provider is the loopback fixture.
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const net = require('node:net');
const { spawn } = require('node:child_process');
const { once } = require('node:events');
const { setTimeout: delay } = require('node:timers/promises');
const assert = require('node:assert/strict');
const { chromium } = require('playwright-core');
const { serve, sourcePdf, exercise } = require('./rust-easyui-scenario.cjs');

async function main() {
  assert.equal(process.platform,'win32');
  const app = path.resolve(process.argv[2]);
  const box = path.resolve(process.argv[3]);
  fs.mkdirSync(box);
  const home = path.join(box,'home');
  const name = '讲义.pdf', filePath = path.join(box,name), secondPath = path.join(box,'另一份.pdf');
  fs.writeFileSync(filePath,sourcePdf());
  fs.copyFileSync(filePath,secondPath);
  const local = net.createServer();
  local.listen(0,'127.0.0.1');
  await once(local,'listening');
  const {port} = local.address();
  await new Promise(resolve=>local.close(resolve));
  const model = await serve();
  const child = spawn(path.join(app,'PDFMathTranslate.exe'),[],{
    cwd:box, env:{ ...process.env, PDF2ZH_HOME:home,
      HTTP_PROXY:'http://127.0.0.1:9', HTTPS_PROXY:'http://127.0.0.1:9',
      NO_PROXY:'localhost,127.0.0.1',
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-address=127.0.0.1 --remote-debugging-port='+port+' --disable-gpu --disable-background-networking --disable-renderer-backgrounding'
    }
  });
  const exit = once(child,'exit');
  let browser,page;
  const shot = async (p,tag)=>{
    console.log('WebView2',tag);
    await p.screenshot({path:path.join(box,tag+'.png'),timeout:15000});
  };
  try {
    const endpoint = 'http://127.0.0.1:'+port;
    for(let i=0;i<180;i++){
      assert.equal(child.exitCode,null,'Windows app exited at startup');
      const targets = await fetch(endpoint+'/json/list').then(r=>r.json()).catch(()=>[]);
      if(targets.some(t=>t.url.startsWith('https://pdfmathtranslate.local/')))break;
      await delay(500);
    }
    browser = await chromium.connectOverCDP(endpoint,{timeout:15000});
    page = browser.contexts().flatMap(c=>c.pages()).find(p=>p.url().startsWith('https://pdfmathtranslate.local/'));
    assert(page,'WebView2 page unavailable');
    const errors=[];
    page.on('pageerror',e=>errors.push(e.message));
    await page.getByRole('button',{name:'渠道管理',exact:true}).waitFor({timeout:90000});
    await page.getByRole('button',{name:'最大化窗口'}).click();
    await page.getByRole('button',{name:'还原窗口'}).waitFor();
    await shot(page,'maximized');
    await page.getByRole('button',{name:'还原窗口'}).click();
    await page.getByRole('button',{name:'最大化窗口'}).waitFor();
    const result=await exercise(page,model,{name,filePath,secondPath,guardDraft:true,shot});
    assert.deepEqual(errors,[]);
    console.log(JSON.stringify(result));
    const outputs=fs.readdirSync(path.join(home,'work','outputs'),{recursive:true});
    assert.equal(outputs.filter(f=>f.endsWith('.pdf')).length,2);
    assert.equal(outputs.filter(f=>f.endsWith('.csv')).length,1);
    await page.getByRole('button',{name:'关闭窗口',exact:true}).click();
    assert.equal((await Promise.race([exit,delay(12000,[-1],{ref:false})]))[0],0,'Window failed to close');
  } catch(e) {
    if(page && !page.isClosed()){
      console.error((await page.locator('main').innerText({timeout:3000}).catch(()=>'' )).slice(0,1800));
      await shot(page,'failure').catch(()=>{});
    }
    throw e;
  } finally {
    if(child.exitCode===null) child.kill();
    await browser?.close().catch(()=>{});
    await model.close();
  }
}
main().catch(e=>{ console.error(e); process.exitCode=1; });
