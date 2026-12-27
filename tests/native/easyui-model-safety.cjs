'use strict';
const assert = require('node:assert/strict');

// Delay the local WebView2 fixture's replies. Never use a live provider.
module.exports = async function checkModelSafety(p, goto, button) {
  await p.setViewportSize({width:1100,height:780});
  await p.emulateMedia({reducedMotion:'reduce'});
  await p.reload();
  await p.locator('main[data-page=workbench]').waitFor();
  await p.evaluate(()=>{
    const host=window.chrome.webview, post=host.postMessage.bind(host);
    window.probes=0;
    window.keyLengths=[];
    window.replace({channelName:'测试网关'});
    host.postMessage=message=>{
      const {action,data}=message;
      if(action==='discardCredential'&&window.holdSwitch){
        window.finishSwitch=()=>{window.holdSwitch=false;post(message);};
        return;
      }
      if(action==='command'&&['testChannel','discoverModels'].includes(data.name)){
        window.probes++;
        window.finishProbe=()=>post(message);
        return;
      }
      if(action==='command'&&data.name==='saveProfile'){
        window.finishSave=()=>{
          if(!window.saveFailure)window.replace({keyReset:window.review.keyReset+1,channelDirty:false});
          post(message);
        };
        return;
      }
      if(action==='field'&&data.field==='apiKey'){
        window.keyLengths.push(data.value.length);
        window.replace({channelDirty:true});
      }
      if(action==='field'&&data.field==='channelName')
        window.replace({channelDirty:true,channelName:data.value});
      return post(message);
    };
  });
  await goto('模型渠道');
  const probes=p.locator('[data-probe-actions] button');
  await button('测试渠道').click();
  await p.locator('[data-component="ModelPicker"] button').first().click();
  await p.getByRole('combobox',{name:'搜索模型'}).fill('model 2');
  await p.keyboard.press('Escape');
  await p.getByRole('listbox').waitFor({state:'hidden'});
  assert(await probes.first().isDisabled(),'probing and testing must be mutually exclusive');
  assert(await probes.last().isDisabled(),'searching should not re-enable an in-flight test');
  assert.equal(await probes.last().getAttribute('data-response'),'loading');
  assert.equal(await p.evaluate(()=>window.probes),1);
  await p.evaluate(()=>window.finishProbe());
  await p.locator('[data-probe-actions] button[data-response=success]').waitFor();
  await button('探测模型').click();
  assert(await probes.last().isDisabled());
  await p.evaluate(()=>window.finishProbe());

  const password=p.getByLabel('API 密钥',{exact:true});
  const name=p.getByLabel('渠道名称',{exact:true});
  const save=p.locator('[data-channel-actions] button').first();
  await password.fill('fixture');
  await password.fill('x'.repeat(8193));
  await password.blur();
  await p.locator('#issue-apiKey').waitFor();
  assert(await save.isDisabled());
  assert(await probes.first().isDisabled());
  assert(await probes.last().isDisabled());
  assert.deepEqual(await p.evaluate(()=>window.keyLengths),[7],'never send a truncated password');
  await button('第二渠道').click();
  await button('继续编辑').click();
  assert.equal((await password.inputValue()).length,8193,'cancelled navigation must preserve the draft');
  await password.fill('replacement');
  await name.fill('a'.repeat(81));
  await name.blur();
  assert(await save.isDisabled());
  assert.equal((await name.inputValue()).length,81,'preserve invalid input for correction');
  await name.fill('新名称');
  await p.evaluate(()=>{window.saveFailure='无法写入本地配置';});
  await save.click();
  assert(await password.isDisabled());
  assert(await name.isDisabled());
  assert(await button('新建').isDisabled());
  assert(await button('第二渠道').isDisabled());
  assert(await probes.last().isDisabled());
  await p.evaluate(()=>window.finishSave());
  await p.getByText('无法写入本地配置').waitFor();
  assert.equal(await password.inputValue(),'replacement');
  await p.evaluate(()=>{window.saveFailure='';});
  await save.click();
  await p.evaluate(()=>window.finishSave());
  await p.locator('[data-channel-actions] button[data-response=success]').waitFor();
  assert.equal(await password.inputValue(),'');
  await name.fill('再次修改');
  await p.getByText('修改未保存').waitFor();
  assert.equal(await save.getAttribute('data-response'),'idle');
  await save.click();
  await p.evaluate(()=>window.finishSave());
  await p.locator('[data-channel-actions] button[data-response=success]').waitFor();
  await p.evaluate(()=>{window.holdSwitch=true;});
  await button('第二渠道').click();
  await p.waitForFunction(()=>!!window.finishSwitch);
  assert(await password.isDisabled(),'do not send new edits while leaving the old channel');
  assert(await save.isDisabled());
  await p.evaluate(()=>window.finishSwitch());
  await p.waitForFunction(()=>window.review.selectedChannel==='2');
  await p.locator('main aside button[aria-label="第二渠道"][aria-pressed=true]:enabled').waitFor();
  assert(await password.isEditable());
  assert(await save.isEnabled());

  await goto('设置');
  await button('高级翻译设置').click();
  const advanced=p.getByRole('dialog',{name:'高级翻译设置',exact:true});
  const key=advanced.locator('[name=term_api_key]');
  const address=advanced.locator('[name=term_base_url]');
  await key.fill('x'.repeat(8193));
  assert(await button('保存高级设置').isDisabled());
  await key.fill('fixture');
  await address.fill('https://example.org:443/v2');
  assert.equal(await key.inputValue(),'fixture','a same-origin path edit must preserve the draft');
  await address.fill('https://other.invalid/v1');
  assert.equal(await key.inputValue(),'');
  await advanced.getByText(/已清空刚才输入的密钥/).waitFor();
  await key.fill('replacement');
  await address.fill('https://');
  assert.equal(await key.inputValue(),'','an invalid address must discard the draft too');
  await address.fill('https://other.invalid/v1');
  await button('保存高级设置').click();
  await advanced.waitFor({state:'hidden'});
  assert(await p.evaluate(()=>!('term_api_key' in window.advanced.settings)));
  await p.reload();
  await p.locator('main[data-page=workbench]').waitFor();
};
