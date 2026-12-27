import { useEffect, useId, useRef, useState, type FormEvent } from 'react';
import { call, type ChannelGuide, type ProviderValue } from './bridge';
import { Button } from './components/ui/Button';
import { Checkbox, Input, Select } from './components/ui/Form';
import { SettleModal } from './components/ui/SettleModal';
import { Alert } from './components/ui/alert';

type Values = Record<string,ProviderValue>;
type Options = {
  active_channel_id:string; active_channel_revision:number; active_channel_name:string;
  service:string; provider_options:Values;
  rpc_doclayout?:string; rpc_doclayout_invalid?:boolean;
  term_service:string; term_model:string; term_base_url:string; term_services:string[];
  term_api_key_set:boolean; term_provider_options:Values;
} & Record<string,unknown>;

const numbers = [
  {key:'min_text_length',label:'最少翻译字符数',min:0,required:true},
  {key:'max_pages_per_part',label:'每批最大页数',min:1},
  {key:'short_line_split_factor',label:'短行拆分系数',min:0,decimal:true,required:true},
  {key:'non_formula_line_iou_threshold',label:'非公式线重叠阈值',min:0,max:1,decimal:true,required:true},
  {key:'figure_table_protection_threshold',label:'图表保护阈值',min:0,max:1,decimal:true,required:true},
  {key:'term_qps',label:'提词每秒请求上限',min:1},
  {key:'term_pool_max_workers',label:'提词并发上限',min:0},
];
const patterns = [
  ['formular_font_pattern','公式字体正则表达式'],['formular_char_pattern','公式字符正则表达式'],
];
const switches = [
  ['skip_scanned_detection','跳过扫描页检测'],
  ['ocr_workaround','强制采用 OCR 兼容模式'],
  ['no_merge_alternating_line_numbers','保留交替行号'],
  ['no_remove_non_formula_lines','保留非公式装饰线'],
  ['skip_formula_offset_calculation','跳过公式偏移计算'],
];
const providerLabels = [
  ['enable_json_mode','JSON 输出'],['send_temperature','发送温度参数'],['send_temprature','发送温度参数'],
  ['temperature','采样温度'],['send_reasoning_effort','发送推理强度'],['reasoning_effort','推理强度'],
  ['send_enable_thinking_param','发送思考开关'],['enable_thinking','启用思考'],['thinking_mode','思考模式'],
  ['timeout','超时秒数'],['num_predict','最大生成词元数'],['api_version','API 版本'],['ali_domains','专业领域'],
];
const layout = 'grid min-w-0 grid-cols-1 gap-3 min-[520px]:grid-cols-2';
const field = 'grid min-w-0 gap-1.5 text-sm font-medium';
const hint = 'text-xs leading-relaxed text-text-secondary';
const value = (data:FormData,key:string)=>String(data.get(key)??'');

function originOf(address:string,defaultUrl:string){
  try {
    const url=new URL(address.trim()||defaultUrl);
    if((url.protocol==='https:'||url.protocol==='http:')&&!url.username&&!url.password)return url.origin;
  } catch { /* An incomplete address cannot inherit a draft key. */ }
  return undefined;
}

function ProviderFields({guide,values,prefix}:{guide?:ChannelGuide; values:Values; prefix:string}){
  const entries=Object.entries(guide?.types??{});
  if(!entries.length)return null;
  return <div className={layout}>
    {entries.map(([name,type])=>{
      const label=providerLabels.find(([suffix])=>name.endsWith(suffix))?.[1]??name;
      const initial=String(values[name]??'');
      return <label key={name} className={field} title={name}>{label}
        {type==='bool'?<Select name={prefix+name} defaultValue={initial} options={[
          {label:'使用默认值',value:''},{label:'开启',value:'true'},{label:'关闭',value:'false'},
        ]}/>:<Input name={prefix+name} type={type==='int'?'number':'text'}
          defaultValue={initial} placeholder={String(guide?.defaults?.[name]??'默认值')}/>}
      </label>;
    })}
  </div>;
}

function readProvider(data:FormData,guide:ChannelGuide|undefined,prefix:string){
  const fields:Values={};
  for(const [name,type] of Object.entries(guide?.types??{})){
    const raw=value(data,prefix+name).trim();
    fields[name]=raw===''?null:type==='bool'?raw==='true':type==='int'?Number(raw):raw;
  }
  return fields;
}

export default function AdvancedSettings({guides,onClose}:{
  guides:Record<string,ChannelGuide>; onClose:()=>void;
}){
  const id=useId();
  const [options,setOptions]=useState<Options>();
  const [term,setTerm]=useState('');
  const [layoutUrl,setLayoutUrl]=useState('');
  const [clear,setClear]=useState(false);
  const termKey=useRef<HTMLInputElement>(null);
  const termAddress=useRef<HTMLInputElement>(null);
  const keyOrigin=useRef<string|undefined>(undefined);
  const [keyProblem,setKeyProblem]=useState('');
  const [keyDiscarded,setKeyDiscarded]=useState(false);
  useEffect(()=>{
    if(keyProblem)termKey.current?.closest('label')?.scrollIntoView({block:'nearest'});
    if(keyDiscarded)termAddress.current?.closest('label')?.scrollIntoView({block:'nearest'});
  },[keyProblem,keyDiscarded]);
  const [compatible,setCompatible]=useState(false);
  const [skipClean,setSkipClean]=useState(false);
  const [dirty,setDirty]=useState(false);
  const [termDirty,setTermDirty]=useState(false);
  const [confirm,setConfirm]=useState<{term:string}|{close:true}>();
  const [busy,setBusy]=useState(false);
  const [error,setError]=useState('');
  useEffect(()=>{
    if(!dirty)return;
    void call('advancedDirty',{dirty:true}).catch(()=>{});
    return ()=>{void call('advancedDirty',{dirty:false}).catch(()=>{});};
  },[dirty]);
  useEffect(()=>{
    let active=true;
    call<Options>('readAdvanced').then(data=>{
      if(active){
        setOptions(data);setTerm(data.term_service);setLayoutUrl(data.rpc_doclayout??'');
        setCompatible(data.enhance_compatibility===true);setSkipClean(data.skip_clean===true);
      }
    }).catch(e=>{if(active)setError(String(e.message??e));});
    return ()=>{active=false;};
  },[]);
  const guide=guides[term];
  const same=term===options?.term_service;
  const stored=!!(same&&options?.term_api_key_set);
  const changeTerm=(next:string)=>{
    setTerm(next);setClear(false);setTermDirty(false);setDirty(true);
    keyOrigin.current=undefined;setKeyProblem('');setKeyDiscarded(false);
  };
  const checkAddress=()=>{
    const input=termKey.current;
    if(!input?.value||!guide?.endpoint)return true;
    const origin=originOf(termAddress.current?.value??'',guide.defaultUrl);
    if(origin&&origin===keyOrigin.current)return true;
    input.value='';
    keyOrigin.current=undefined;setKeyProblem('');setKeyDiscarded(true);
    return false;
  };

  async function save(event:FormEvent<HTMLFormElement>){
    event.preventDefault();
    if(!options||busy||confirm||(!clear&&keyProblem))return;
    if(!clear&&!checkAddress())return;
    const data=new FormData(event.currentTarget);
    const settings:Record<string,unknown>={
      provider_options:readProvider(data,guides[options.service],'main.'),
      term_service:clear?'':term,
      enhance_compatibility:compatible,
      skip_clean:skipClean,
    };
    if(options.rpc_doclayout_invalid||layoutUrl.trim()!==(options.rpc_doclayout??'')){
      settings.rpc_doclayout=layoutUrl.trim();
    }
    for(const {key} of numbers)settings[key]=value(data,key)===''?null:Number(value(data,key));
    for(const [key] of patterns)settings[key]=value(data,key)||null;
    for(const [key] of switches)settings[key]=data.has(key);
    if(clear){
      settings.term_api_key='';
    }else if(term){
      if(guide?.model)settings.term_model=value(data,'term_model').trim();
      if(guide?.endpoint)settings.term_base_url=value(data,'term_base_url').trim();
      const secret=value(data,'term_api_key').trim();
      if(secret||!same)settings.term_api_key=secret;
      settings.term_provider_options=readProvider(data,guide,'term.');
    }
    setError('');
    setBusy(true);
    try{
      await call('saveAdvanced',{channel:options.active_channel_id,revision:options.active_channel_revision,settings});
      onClose();
    }catch(e){
      setError(e instanceof Error?e.message:String(e));
      setBusy(false);
    }
  }
  const close=()=>{
    if(busy||confirm)return;
    if(dirty)setConfirm({close:true});
    else onClose();
  };
  return <SettleModal open onClose={close} title="高级翻译设置" size="lg" className="max-w-2xl" hideCloseButton={busy} closeOnBackdrop={false}
    footer={<>
      <Button variant="secondary" onClick={close} disabled={busy}>取消</Button>
      <Button type="submit" form={id} isLoading={busy} disabled={!options||(!clear&&!!keyProblem)}>保存高级设置</Button>
    </>}>
    {confirm&&<SettleModal open size="sm" hideCloseButton closeOnBackdrop={false}
      title={'close' in confirm?'高级设置尚未保存':'切换提词引擎？'}
      description={'close' in confirm?'关闭将放弃本次高级设置修改。':'切换将放弃当前提词引擎尚未保存的地址、模型、密钥及参数修改。'}
      onClose={()=>setConfirm(undefined)}
      footer={<>
        <Button variant="secondary" onClick={()=>setConfirm(undefined)}>继续编辑</Button>
        <Button variant="destructive" onClick={()=>{
          if('close' in confirm)onClose();
          else{changeTerm(confirm.term);setConfirm(undefined);}
        }}>{'close' in confirm?'放弃并关闭':'放弃并切换'}</Button>
      </>}/>}
    {error&&<p role="alert" className="mb-2 max-h-14 overflow-y-auto wrap-anywhere text-sm text-rose-500">{error}</p>}
    {!options&&!error&&<p role="status">正在读取设置…</p>}
    {options&&<form id={id} onSubmit={save} autoComplete="off"
      onChange={event=>{if(!(event.target instanceof HTMLSelectElement&&event.target.name==='term_service'))setDirty(true);}}
      className="max-h-[min(58vh,calc(100dvh-15rem))] min-w-0 overflow-y-auto overscroll-contain p-1.5 wrap-anywhere">
      <fieldset disabled={busy} className="grid min-w-0 grid-cols-1 gap-5">
      <section className="grid min-w-0 gap-2">
        <label className={field}>远程排版服务地址
          <Input name="rpc_doclayout" type="url" maxLength={2048} spellCheck={false}
            placeholder="https://…" aria-describedby={id+'-layout'}
            value={layoutUrl} onChange={event=>setLayoutUrl(event.target.value)}/>
        </label>
        <p id={id+'-layout'} className="text-sm font-medium">留空本机排版，填写后会向该地址发送页面图片。仅使用可信的 HTTP(S) 地址，请勿填写密钥。</p>
        {options.rpc_doclayout_invalid&&<Alert tone="warning">原排版地址无效，已隐藏并停用。请重新填写，或留空保存以清除。</Alert>}
        {layoutUrl&&<Button type="button" size="sm" className="justify-self-start" variant="secondary"
          onClick={()=>{setLayoutUrl('');setDirty(true);}}>清空排版地址</Button>}
      </section>
      <section className="grid min-w-0 gap-3 border-t border-border pt-4">
        <h3 className="font-semibold">正文引擎 · {options.service}</h3>
        <p className={hint}>当前渠道为「{options.active_channel_name}」。同一引擎的渠道共用这些参数。保存后对新任务生效。</p>
        <ProviderFields guide={guides[options.service]} values={options.provider_options} prefix="main."/>
      </section>
      <section className="grid min-w-0 gap-3 border-t border-border pt-4">
        <label className={field}>自动提取术语的引擎
          <Select value={term} name="term_service" onChange={e=>{
            if(termDirty)setConfirm({term:e.target.value});
            else changeTerm(e.target.value);
          }}
            options={[{label:'跟随正文翻译',value:''},...options.term_services.map(s=>({label:s,value:s}))]}/>
        </label>
        {!term&&!options.term_services.includes(options.service)&&<Alert tone="warning">当前正文引擎不支持提取术语。请选择独立的提词引擎。</Alert>}
        {guide&&<div className="grid min-w-0 gap-3" key={term} onChange={()=>setTermDirty(true)}>
          <fieldset disabled={clear} className="grid min-w-0 gap-3 disabled:opacity-60">
          {guide.endpoint&&<label className={field}>提词服务地址
            <Input name="term_base_url" ref={termAddress} defaultValue={same?options.term_base_url:guide.defaultUrl}
              aria-describedby={keyDiscarded?id+'-term-address':undefined} onChange={checkAddress}/>
            {!clear&&keyDiscarded&&<span id={id+'-term-address'} role="status" className={hint}>提词服务地址已变更，已清空刚才输入的密钥。请确认地址后重新填写。</span>}
          </label>}
          {guide.model&&<label className={field}>提词模型
            <Input name="term_model" maxLength={256} defaultValue={same?options.term_model:guide.defaultModel}/>
          </label>}
          {guide.key&&<label className={field}>提词密钥
            <Input name="term_api_key" ref={termKey} type="password" autoComplete="new-password"
              placeholder={stored?'已保存，留空沿用':'输入密钥'}
              error={keyProblem} aria-invalid={!!keyProblem} aria-describedby={keyProblem?id+'-term-key':undefined}
              onChange={event=>{
                const text=event.target.value;
                keyOrigin.current=originOf(termAddress.current?.value??'',guide.defaultUrl);
                setKeyDiscarded(false);
                setKeyProblem(text.length>8192?'提词密钥最多可输入 8192 个字符。':
                  text.includes('\0')?'提词密钥包含无效字符，请重新填写。':'');
              }}/>
            {!clear&&keyProblem&&<span id={id+'-term-key'} role="alert" className="text-xs text-rose-700 dark:text-rose-300">{keyProblem}</span>}
          </label>}
          <ProviderFields guide={guide} values={same?options.term_provider_options:{}} prefix="term."/>
          </fieldset>
          {guide.key&&stored&&<Checkbox label="停用独立提词引擎并清除已保存的提词密钥" checked={clear} onChange={e=>setClear(e.target.checked)}/>}
          {clear&&<Alert tone="warning">保存后将删除此提词密钥并改为跟随正文翻译。{!options.term_services.includes(options.service)&&'当前正文引擎不支持提取术语。'}</Alert>}
        </div>}
      </section>
      <section className="grid min-w-0 gap-3 border-t border-border pt-4">
        <h3 className="font-semibold">分批、提词与排版</h3>
        <div className={layout}>{numbers.map(({key,label,min,max,decimal,required})=>
          <label key={key} className={field}>{label}
            <Input type="number" name={key} min={min} max={max} step={decimal?'any':1} required={required}
              defaultValue={String(options[key]??'')} placeholder={required?'':'使用默认值'}/>
          </label>)}
        </div>
        {patterns.map(([key,label])=><label key={key} className={field}>{label}
          <Input name={key} defaultValue={String(options[key]??'')} placeholder="留空使用内置规则" spellCheck={false}/>
        </label>)}
        <p className={hint}>开启短行拆分时，系数至少为 0.1。重叠和保护阈值范围为 0 到 1。</p>
        <Checkbox name="enhance_compatibility" label="增强兼容性" checked={compatible} onChange={e=>setCompatible(e.target.checked)}/>
        <p className={hint}>启用后双语输出固定为译文在前，关闭富文本样式并跳过 PDF 清理。停用后恢复原选项。</p>
        <Checkbox name="skip_clean" label="跳过 PDF 清理" checked={compatible||skipClean} disabled={compatible} onChange={e=>setSkipClean(e.target.checked)}/>
        {switches.map(([key,label])=><Checkbox key={key} label={label} name={key} defaultChecked={options[key]===true}/>)}
        <p className={hint}>开启图片文字识别时，自动 OCR 优先于手动扫描检测选项。</p>
      </section>
      </fieldset>
    </form>}
  </SettleModal>;
}
