import { lazy, Suspense, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { createRoot } from 'react-dom/client';
import { Minus, Square, Copy, X } from 'lucide-react';
import { motion, MotionConfig } from 'framer-motion';
import { DocumentMark } from './components/DocumentMark';
import type { PreviewSelection, PreviewMemory } from './DocumentPreview';
import { useMotionReduced, useSystemMotionReduced } from './lib/motion-preference';
import { FileSpreadsheet, SlidersHorizontal, BookOpen, Star, FileText, Files, History, Network, ListChecks, Settings as SettingsIcon, PanelsTopLeft, FolderOpen, ScanSearch, Radio, ArrowRight, ChevronLeft, ChevronRight, Moon, Sun } from 'lucide-react';
import { Progress } from '@base-ui/react/progress';
import { GlassNavbar } from './components/ui/GlassNavbar';
import appMark from './assets/app-mark.png';
import { SpotlightCard } from './components/ui/SpotlightCard';
import { motionTransitions } from './lib/motion-tokens';
import { AnimatedFileUpload } from './components/ui/AnimatedFileUpload';
import type { ColumnDef } from './components/ui/AdvancedDataTable';
import { ExpandableDataRow, type DataRowItem } from './components/ui/ExpandableDataRow';

import { MorphingButton } from './components/ui/MorphingButton';
import { Stepper } from './components/ui/stepper';
import { Button } from './components/ui/Button';
import { SmoothAccordion } from './components/ui/SmoothAccordion';
import { Badge } from './components/ui/badge';
import { Alert } from './components/ui/alert';
import { Input, Select } from './components/ui/Form';
import { StretchSwitch } from './components/ui/StretchSwitch';
import { call, connect, importBatch, upload, type State, type Task, type Choice } from './bridge';
import './styles/entry.css';

const edges={
  top:'inset-x-2 top-0 h-1 cursor-ns-resize',bottom:'inset-x-2 bottom-0 h-1 cursor-ns-resize',
  left:'inset-y-2 left-0 w-1 cursor-ew-resize',right:'inset-y-2 right-0 w-1 cursor-ew-resize',
  tl:'left-0 top-0 size-2 cursor-nwse-resize',br:'bottom-0 right-0 size-2 cursor-nwse-resize',
  tr:'right-0 top-0 size-2 cursor-nesw-resize',bl:'bottom-0 left-0 size-2 cursor-nesw-resize',
};
function ResizeEdges(){
  return Object.entries(edges).map(([edge,placement])=><div key={edge} aria-hidden
    className={'fixed z-[60] touch-none select-none [app-region:no-drag] '+placement}
    onPointerDown={event=>{if(event.button===0){event.preventDefault();invoke('window',{op:'resize',edge});}}}/>);
}
function useMaximized(enabled:boolean){
  const [maximized,setMaximized]=useState(false);
  useEffect(()=>{
    if(!enabled)return;
    const receive=(event:Event)=>setMaximized((event as CustomEvent<boolean>).detail);
    window.addEventListener('host-maximized',receive);
    void call<boolean>('window',{op:'query'}).then(v=>setMaximized(v===true)).catch(report);
    return ()=>window.removeEventListener('host-maximized',receive);
  },[enabled]);
  return maximized;
}
function WindowControls({maximized}:{maximized:boolean}){
  const label=maximized?'还原窗口':'最大化窗口';
  return <div className="flex shrink-0 items-center gap-0.5 border-l border-border pl-1.5" role="group" aria-label="窗口操作">
    <Button variant="ghost" size="icon" className="size-8 rounded-full" aria-label="最小化窗口" title="最小化" onClick={()=>invoke('window',{op:'minimize'})}><Minus size={16}/></Button>
    <Button variant="ghost" size="icon" className="size-8 rounded-full" aria-label={label} title={label} onClick={()=>invoke('window',{op:'toggle'})}>{maximized?<Copy size={14}/>:<Square size={13}/>}</Button>
    <Button variant="ghost" size="icon" className="size-8 rounded-full hover:bg-red-600 hover:text-white" aria-label="关闭窗口" title="关闭" onClick={()=>invoke('window',{op:'close'})}><X size={16}/></Button>
  </div>;
}

const navigation=[
  {id:'workbench',label:'翻译工作台',icon:<PanelsTopLeft size={17}/>},
  {id:'results',label:'文档输出',icon:<Files size={17}/>},
  {id:'glossary',label:'术语表',icon:<BookOpen size={17}/>},
  {id:'tasks',label:'任务队列',icon:<ListChecks size={17}/>},
  {id:'channels',label:'模型渠道',icon:<Network size={17}/>},
  {id:'calls',label:'调用记录',icon:<History size={17}/>},
  {id:'settings',label:'设置',icon:<SettingsIcon size={17}/>},
];

const sectionClass='min-w-0 grid-cols-1 rounded-3xl border border-border bg-surface p-5 shadow-sm sm:p-6';
const quiet='text-sm text-text-secondary';
const command=(name:string,identity?:string|null)=>call<{success:boolean}|null>('command',{name,id:identity});
const field=(name:string,value:string|boolean)=>call('field',{field:name,value});

function Action({name,children,disabled,variant='secondary'}:{name:string;children:ReactNode;disabled?:boolean;variant?:'secondary'|'ghost'|'primary'}) {
  return <Button type="button" variant={variant} disabled={disabled} onClick={()=>void command(name).catch(report)}>{children}</Button>;
}

// Tables and history are only needed after leaving the initial workbench.
const table=()=>import('./components/ui/AdvancedDataTable');
type Tables=Awaited<ReturnType<typeof table>>;
const AdvancedDataTable=lazy(()=>table().then(m=>({default:m.AdvancedDataTable}))) as Tables['AdvancedDataTable'];
const DataTable=lazy(()=>table().then(m=>({default:m.DataTable}))) as Tables['DataTable'];
const DataTableContent=lazy(()=>table().then(m=>({default:m.DataTableContent})));
const PendingDocuments=lazy(()=>import('./PendingDocuments'));
const Preview=lazy(()=>import('./DocumentPreview'));
const CallHistory=lazy(()=>import('./CallHistory').then(m=>({default:m.CallHistory})));
const AdvancedSettings=lazy(()=>import('./AdvancedSettings'));
const ModelPicker=lazy(()=>import('./components/ui/ModelPicker').then(m=>({default:m.ModelPicker})));
const SettleModal=lazy(()=>import('./components/ui/SettleModal').then(m=>({default:m.SettleModal})));

function ConfirmAction({name,label,description,disabled,title,entry,identity}:{
  name:'clearHistory'|'deleteChannel'|'deleteGlossary'|'clearFiles';entry?:GlossaryRow;identity?:string|null;label:string;description:string;disabled?:boolean;title?:string;
}) {
  const [open,setOpen]=useState(false);
  const [pending,setPending]=useState(false);
  const close=()=>{if(!pending)setOpen(false);};
  const confirm=async()=>{
    if(pending||disabled)return;
    setPending(true);
    try{if(name==='deleteGlossary')await call(name,{rowKey:entry?.rowKey});else await command(name,identity);}
    catch(error){report(error);}
    finally{setPending(false);setOpen(false);}
  };
  return <>
    <Button variant="ghost" disabled={disabled} title={title} onClick={()=>setOpen(true)}>{label}</Button>
    {open&&!disabled&&<Suspense fallback={<span data-modal-pending="" role="status">正在加载…</span>}>
    <SettleModal open onClose={close} title={label} size="sm" hideCloseButton
      description={<span className="block max-h-[40vh] overflow-y-auto wrap-anywhere whitespace-pre-wrap">{description}</span>}
      footer={<>
        <Button variant="secondary" disabled={pending} onClick={close}>取消</Button>
        <Button variant="destructive" isLoading={pending} disabled={pending} onClick={confirm}>
          {name==='clearHistory'?'确认清除':name==='clearFiles'?'确认清空':'确认删除'}
        </Button>
      </>}/>
    </Suspense>}
  </>;
}

function ProgressBar({label,value,paused=false}:{label:string;value:number|null;paused?:boolean}) {
  return <Progress.Root aria-label={label} value={value===null?null:Math.max(0,Math.min(100,value))} locale="zh-CN">
    <Progress.Track className="h-1.5 overflow-hidden rounded-full bg-surface-raised">
      <Progress.Indicator data-progress-fill="" data-paused={paused||undefined}/>
    </Progress.Track>
  </Progress.Root>;
}

// Migrated tasks sometimes have no percentage. Never report a missing measurement as 0%.
function progressOf(task:Task) {
  if(task.progress===null||!Number.isFinite(task.progress))return task.status==='done'?100:null;
  return Math.min(100,Math.max(0,Math.round(task.progress)));
}

function CancelTask({task}:{task:Task}) {
  const [pending,setPending]=useState(false);
  if(task.terminal||task.saving||task.cancelling)return null;
  return <Button variant="secondary" disabled={pending} onClick={async()=>{
    if(pending)return;
    setPending(true);
    try {await call('taskAction',{id:task.id,name:'cancel'});}
    catch(error){report(error);}
    finally {setPending(false);}
  }}>{pending?'正在请求取消…':'取消任务'}</Button>;
}

function report(error:unknown) {window.dispatchEvent(new CustomEvent('desktop-error',{detail:error instanceof Error?error.message:String(error)}));}
function invoke(action:string,data?:object) {void call(action,data).catch(report);}

function AsyncAction({name,identity,label,busy,success,disabled,icon,primary=false,onSuccess,onError,onPending}:{onPending?:(pending:boolean)=>void;onError?:(e:unknown)=>void;name:string;identity?:string;label:string;busy:string;success:string;disabled?:boolean;icon?:ReactNode;primary?:boolean;onSuccess?:()=>void}) {
  const [status,setStatus]=useState<'idle'|'loading'|'success'|'error'>('idle');
  useEffect(()=>{if(status==='success'||status==='error'){const timer=window.setTimeout(()=>setStatus('idle'),1700);return()=>clearTimeout(timer);}},[status]);
  return <MorphingButton type="button" variant={primary ? "primary" : "secondary"} idleIcon={icon} className={primary ? "bg-accent text-surface hover:bg-accent/90" : undefined} status={status} idleText={label} loadingText={busy} successText={success} errorText="操作未完成" disabled={disabled||status==='loading'} onClick={async()=>{
    setStatus('loading');onPending?.(true);
    try{const result=await command(name,identity);setStatus(result?.success===false?'error':'success');if(result?.success!==false)onSuccess?.();}
    catch(error){setStatus('error');(onError??report)(error);}
    finally{onPending?.(false);}
  }}/>;
}

function TextField({name,label,value,placeholder,type='text',problem,onEdit}:{problem?:string;name:string;label:string;value:string;placeholder?:string;type?:'text'|'password';onEdit?:(value:string)=>void}) {
  const [text,setText]=useState(value);
  const [editing,setEditing]=useState(false);
  const invalidDraft=Boolean(onEdit&&problem);
  const limit=name==='pages'?4000:name.endsWith('Directory')?32767:undefined;
  useEffect(()=>{if(!editing&&!invalidDraft)setText(value);},[value,editing,invalidDraft]);
  return <label className="grid min-w-0 gap-1.5 text-sm font-medium">{label}<Input aria-label={label} id={'field-'+name} maxLength={limit} inputMode={name==='qps'||name==='poolSize'?'numeric':undefined} error={problem} aria-invalid={!!problem} aria-describedby={problem?'issue-'+name:undefined} type={type} value={text} placeholder={placeholder} onFocus={()=>setEditing(true)} onBlur={()=>setEditing(false)} onChange={event=>{
    setText(event.target.value);
    if(onEdit)onEdit(event.target.value);
    else invoke('field',{field:name,value:event.target.value});
  }}/>{problem&&<span id={'issue-'+name} role="alert" className="text-xs text-rose-700 dark:text-rose-300">{problem}</span>}</label>;
}

function Pick({name,label,value,options}:{name:string;label:string;value:string|null;options:Choice[]}) {
  return <label className="grid min-w-0 gap-1.5 text-sm font-medium">{label}<Select aria-label={label} value={value??''} options={options.map(({code,label})=>({value:code,label}))} onChange={event=>invoke('field',{field:name,value:event.target.value})}/></label>;
}

function Toggle({name,label,value,disabled}:{name:string;label:string;value:boolean;disabled?:boolean}) {
  return <StretchSwitch checked={value} label={label} disabled={disabled} onChange={next=>invoke('field',{field:name,value:next})}/>;
}

function Status({task}:{task:Task}) {
  return <Badge tone={task.status==='done'?(task.saveError||!task.savedFiles.length||!!task.unsavedKinds?.length?'warning':'success'):task.status==='failed'?'danger':task.status==='cancelled'?'warning':'neutral'}>{task.statusLabel}</Badge>;
}

function WorkerStats({task}:{task:Task}) {
  const {totalSeconds, peakRssBytes, layoutCacheHits, mainTokens, termTokens}=task;
  if(!totalSeconds && !peakRssBytes) return null;
  const duration=totalSeconds && totalSeconds>=60
    ? Math.floor(totalSeconds/60)+' 分 '+Math.floor(totalSeconds%60)+' 秒'
    : (totalSeconds??0).toFixed(1)+' 秒';
  const tokens=(mainTokens??0)+(termTokens??0);
  return <div className="flex flex-wrap gap-x-4 gap-y-1 text-xs tabular-nums text-text-secondary" aria-label="本次翻译用量">
    {!!totalSeconds&&<span>用时 {duration}</span>}
    {!!peakRssBytes&&<span title="仅统计本次翻译工作进程，不含界面和外部模型。">工作进程峰值 {Math.ceil(peakRssBytes/1048576)} MiB</span>}
    {!!layoutCacheHits&&<span>复用 {layoutCacheHits} 页版面</span>}
    {!!tokens&&<span title={'正文 '+(mainTokens??0)+' · 术语 '+(termTokens??0)}>{tokens.toLocaleString('zh-CN')} Token</span>}
  </div>;
}

function WorkerWarnings({task}:{task:Task}) {
  return <>
    {!!task.skippedScans&&<Alert tone="warning">有 {task.skippedScans} 页未识别扫描图像。需要翻译这些内容时，请启用 OCR 并重试。</Alert>}
    {task.extractionComplete===false&&<Alert tone="warning">部分术语未能提取。请核对译文和术语表。</Alert>}
  </>;
}

function TaskProgress({task,compact=false}:{task:Task;compact?:boolean}) {
  const progress=progressOf(task);
  const stopped=task.status==='failed'||task.status==='cancelled'||!!task.cancelling;
  const active=task.status==='done'?4:task.status==='queued'?-1:task.phase==='finalizing'?2:task.phase==='running'?1:0;
  return <div className="grid min-w-0 grid-cols-1 gap-3" data-progress-state={task.status}>
    <div className="flex items-center justify-between gap-3">
      <strong className="min-w-0 truncate" title={task.filename}>{task.filename}</strong>
      <span role="status" className="shrink-0"><Status task={task}/></span>
    </div>
    {!stopped&&!compact&&<Stepper current={active} steps={[{title:'准备'},{title:'翻译'},{title:'整理'},{title:'完成'}]}/>}
    <div className="flex justify-between gap-3 text-xs text-text-secondary">
      <span className="min-w-0 wrap-anywhere">{task.error||task.stage}</span>
      {progress!==null&&<span className="font-medium tabular-nums">{progress}%</span>}
    </div>
    {(!stopped||progress!==null)&&<ProgressBar value={progress} paused={stopped} label="翻译进度"/>}
    <WorkerStats task={task}/>
    <WorkerWarnings task={task}/>
    {task.glossaryReused&&<p className={quiet}>已复用{task.glossaryScope==='document'?'全文':'所选页'}术语表，跳过本次提取</p>}
  </div>;
}

type PreviewIntent = {target:string; select:(id:string)=>void; clear:()=>void};
function Workbench({state,task,go,memory,intent}:{state:State;task?:Task;go:(page:string)=>void;memory:PreviewMemory;intent:PreviewIntent}) {
  const hasDocument=Boolean(state.files.length || task);
  const removingLast=useRef(false);
  useLayoutEffect(()=>{
    if(!state.files.length&&removingLast.current&&document.activeElement===document.body)
      document.querySelector<HTMLElement>('[data-drop-zone]')?.focus();
    removingLast.current=false;
  },[state.files.length]);
  // A batch may select the last (queued) PDF. Report the live worker separately
  // without redirecting the reader or replacing their preview.
  const running=state.tasks.find(item=>item.status==='running');
  const activity=task?.status==='running'?task:running??task;
  const result=task?.status==='done'&&!state.selectedFile?task:undefined;
  const showProgress=activity&&activity.id!==result?.id;
  const reduced=useMotionReduced();
  const destination=state.workSaveDestination || state.taskDirectory || state.defaultDirectory || state.saveDirectory;
  const [termSettings,setTermSettings]=useState(false);
  useEffect(()=>{
    const browse=(event:KeyboardEvent)=>{
      if(!event.ctrlKey || event.key.toLowerCase()!=='o')return;
      event.preventDefault();
      // Guard the lazy-loading interval as well as the mounted dialog.
      if(event.repeat || !state.ready || state.importBusy || termSettings)return;
      if(document.querySelector('[role="dialog"],dialog[open],[data-modal-pending],[data-page-scroll][inert]'))return;
      invoke('browsePdf');
    };
    window.addEventListener('keydown',browse);
    return ()=>window.removeEventListener('keydown',browse);
  },[state.ready,state.importBusy,termSettings]);
  const canExtract=state.canExtractTerms!==false;
  const formats=[state.dual && '双语对照', state.mono && '仅译文', state.autoTerms && (canExtract?'术语表':'提词需独立引擎')].filter(Boolean).join('、');
  const options=[
    {id:'format', title:'页码与输出', subtitle:[state.allPages?'全部页面':state.pages || '指定页码', formats].filter(Boolean).join(' · '),
     content:<div className="grid min-w-0 grid-cols-1 gap-3">
       <Toggle name="allPages" label="全部页面" value={state.allPages}/>
       {!state.allPages&&<TextField name="pages" label="页码范围" value={state.pages} placeholder="例如 1,3,6-8"/>}
       <Toggle name="dual" label="双语对照" value={state.dual}/>
       <Toggle name="mono" label="仅译文" value={state.mono}/>
       {!state.dual&&!state.mono&&<p className="text-sm text-amber-800 dark:text-amber-200">请开启上方任意一种 PDF 输出。</p>}
       <Toggle name="autoTerms" label="提取术语" value={canExtract&&state.autoTerms} disabled={!canExtract}/>
       {state.ready&&!canExtract&&<div className="grid gap-1.5">
         <p className={quiet}>当前正文引擎不支持提词，本次不会提取术语。可在高级设置中指定独立提词引擎。</p>
         <Button size="sm" variant="secondary" onClick={()=>setTermSettings(true)}>配置提词引擎</Button>
       </div>}
       {termSettings&&<Suspense fallback={null}><AdvancedSettings guides={state.channelGuides} onClose={()=>setTermSettings(false)}/></Suspense>}
       {state.host==='rust'&&<>
         {!state.allPages&&<Toggle name="selectedPagesOnly" label="只输出所选页面" value={!!state.selectedPagesOnly}/>}
         {state.dual&&<>
           <Toggle name="alternatePages" label="原文与译文交替分页" value={!!state.alternatePages}/>
           <Toggle name="translationFirst" label="译文在前" value={!!state.enhanceCompatibility||!!state.translationFirst} disabled={state.enhanceCompatibility}/>
           {state.enhanceCompatibility&&<p className={quiet}>高级设置已启用增强兼容性，双语输出固定为译文在前。</p>}
         </>}
         <Pick name="watermarkMode" label="水印" value={state.watermarkMode??'watermarked'} options={[
           {code:'watermarked',label:'添加水印'},{code:'no_watermark',label:'不加水印'},{code:'both',label:'同时生成两种版本'}
         ]}/>
       </>}
       {canExtract&&state.autoTerms&&!state.ignoreCache&&state.host==='rust'&&<p className={quiet}>术语表按论文保存在本机。同一文件和翻译设置再次使用时会自动复用。</p>}
     </div>},
    {id:'directory',title:'保存位置',subtitle:state.useSourceDirectory?'源文件旁':destination,
     content:<div className="grid min-w-0 grid-cols-1 gap-3">
       {state.files.some(f=>f.legacyWeb)?<p className={quiet}>旧 Web 原文没有源目录，请为本批选择保存目录。</p>
         :<Toggle name="useSourceDirectory" value={state.useSourceDirectory} label="直接保存到源 PDF 旁边"/>}
       {!state.useSourceDirectory&&<><TextField name="taskDirectory" label="本次目录" value={state.taskDirectory} placeholder={state.defaultDirectory??state.saveDirectory}/>
         <Button size="sm" variant="secondary" onClick={()=>invoke('folder',{target:'task'})}><FolderOpen size={15}/>选择目录</Button>
         {state.taskDirectory&&<Button variant="ghost" size="sm" onClick={()=>invoke('field',{field:'taskDirectory',value:''})}>恢复默认目录</Button>}</>}
       <p className={quiet+' break-all'}>{state.useSourceDirectory?'每份译文直接保存在源文件旁。':'本批自动保存到 '+destination+'，按文章建文件夹。'}</p>
     </div>},
  ];
  return <div data-workspace-panes="" className="grid min-w-0 grid-cols-1 items-start gap-5 lg:gap-7 min-[900px]:grid-cols-[minmax(0,1fr)_18rem] min-[1150px]:grid-cols-[minmax(0,1fr)_20rem]">
    <div className="contents min-[900px]:grid min-[900px]:min-w-0 min-[900px]:grid-cols-[minmax(0,1fr)] min-[900px]:gap-5">
      <section aria-label="文件导入" className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-3">
        <SpotlightCard data-component="SpotlightCard" {...(reduced?{onMouseMove:()=>{}}:{})} className={hasDocument?'rounded-2xl p-2 shadow-sm':'rounded-3xl border-white/70 bg-white/80 p-3 shadow-sm dark:border-white/10 dark:bg-slate-900/80 sm:p-4'}>
        <div data-component="AnimatedFileUpload">
          <AnimatedFileUpload accept=".pdf" multiple maxFiles={500} maxSize={0}
          variant={hasDocument?'compact':'standard'} disabled={!state.ready || state.importBusy} externalCompletedList
          dropIcon={hasDocument?undefined:<DocumentMark/>}
          dropTitle={hasDocument?'添加 PDF':'拖入要翻译的 PDF'} dragTitle="松开即可添加 PDF" shortcut="Control+O"
          dropSubtitle={hasDocument?null:<>
            或<span className="browse-label">点击选择文件</span>，支持多份
            <kbd aria-hidden="true" className="shortcut">Ctrl + O</kbd>
          </>}
          onBatch={state.host==='rust'?files=>void importBatch(files,state.files.length).catch(report):undefined}
          uploadHandler={async item=>{if(!item.rawFile)throw new Error('文件不可用');await upload(item.rawFile);}}/></div></SpotlightCard>
        {state.importBusy&&<div className="grid gap-2 px-1">
          <p role="status" className={quiet+' flex items-center justify-between'}>
            正在导入文档 <span className="tabular-nums">{state.importDone??0} / {state.importTotal||'…'}</span>
          </p>
          <ProgressBar label="导入进度" value={state.importTotal?100*(state.importDone??0)/state.importTotal:null}/>
        </div>}
        {!!state.importErrors?.length&&<label className="grid gap-2 text-sm">
          未导入 {state.importErrors.length} 份，可复制下列文件名和原因，修正后重新选择。
          <textarea aria-label="未导入的文件与原因" className="w-full rounded-xl border border-border bg-surface p-2" readOnly
            rows={Math.min(6,state.importErrors.length+1)} value={state.importErrors.join('\n')}/>
        </label>}
      </section>
      {showProgress&&<section className={'workspace-card grid min-w-0 grid-cols-1 gap-3 rounded-2xl border border-border bg-surface p-4 '+(activity.terminal?'order-last':'')} aria-label="任务状态">
        <div className="flex items-center justify-between gap-2">
          <h2 className="text-sm font-semibold">{activity.terminal?'最近任务':state.selectedFile||activity!==task?'后台翻译进度':'翻译进度'}</h2>
          <div className="flex gap-2"><CancelTask key={activity.id} task={activity}/><Button variant="ghost" size="sm" onClick={()=>go('tasks')}>任务队列</Button></div>
        </div>
        <TaskProgress key={activity.id} task={activity} compact={activity.terminal}/>
        {state.batchSummary.startsWith('本批 ')&&<p className={quiet}>{state.batchSummary}</p>}
      </section>}
      {result&&<section className="workspace-card grid min-w-0 grid-cols-1 gap-2 rounded-2xl border border-border bg-surface p-4" aria-label="翻译结果">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div role="status" className="flex flex-wrap items-center gap-3"><Status task={result}/><WorkerStats task={result}/></div>
          <div className="flex gap-1">
            {!showProgress&&<Button variant="ghost" size="sm" onClick={()=>go('tasks')}>任务队列</Button>}
            <Button variant="secondary" size="sm" onClick={()=>go('results')}>查看全部结果</Button>
          </div>
        </div>
        <WorkerWarnings task={result}/>
        <FileActions key={result.id} task={result} compact/>
        {result.glossaryReused&&<p className={quiet}>已复用{result.glossaryScope==='document'?'全文':'所选页'}术语表，跳过本次提取</p>}
        {!showProgress&&state.batchSummary.startsWith('本批 ')&&<p className="text-xs text-text-secondary">{state.batchSummary}</p>}
      </section>}
      {hasDocument&&<div className="order-last min-w-0 min-[900px]:order-none"><Suspense fallback={<p role="status" className={quiet}>正在加载预览…</p>}><Preview key={state.selectedFile || task?.id} state={state} task={task} memory={memory} requested={intent.target===(state.selectedFile||task?.id)} onFocused={intent.clear}/></Suspense></div>}
      {!state.assetsReady&&<Alert action={<Action name="prepareAssets">准备资源</Action>}>{state.assetsState}</Alert>}
    </div>
    <aside id="translation-options" tabIndex={-1} aria-label="翻译设置" className="grid min-w-0 scroll-mt-24 grid-cols-1 content-start gap-6 rounded-3xl border border-border bg-surface p-5 shadow-sm sm:p-6">
      {state.files.length>0&&<section aria-label="待译文档" className="grid gap-2">
        <div className="flex items-center justify-between">
          <h2 className="text-sm font-semibold">待译文档 <span className="text-text-muted">{state.files.length}</span></h2>
          {state.files.length===1
            ? <Action name="clearFiles" variant="ghost" disabled={state.importBusy}>清空</Action>
            : <ConfirmAction key={state.files.length} name="clearFiles" label="清空" disabled={state.importBusy}
                description={'将移除全部 '+state.files.length+' 份待译文档，包括搜索结果以外的文件。原始 PDF 和已提交的翻译任务会保留。'}/>}
        </div>
        <Suspense fallback={<p className={quiet} role="status">正在读取文件列表…</p>}>
          <PendingDocuments files={state.files} selected={state.selectedFile} busy={state.importBusy}
            select={intent.select} remove={id=>{
              removingLast.current=state.files.length===1;
              void call('removeFile',{id}).catch(error=>{removingLast.current=false;report(error);});
            }}/>
        </Suspense>
      </section>}
      <section className="grid min-w-0 grid-cols-1 gap-4">
        <h2 className="flex items-center gap-2 text-[15px] font-semibold">
          <SlidersHorizontal aria-hidden size={16} className="text-blue-600 dark:text-blue-300"/>翻译设置
        </h2>
        <div className="grid grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] items-end gap-1.5">
          <Pick name="source" label="源语言" value={state.source} options={state.languages}/><ArrowRight size={13} className="mb-3 text-text-muted"/><Pick name="target" label="目标语言" value={state.target} options={state.targets}/>
        </div>
        <SmoothAccordion items={options} allowMultiple className="divide-border rounded-none border-x-0 bg-transparent [&_button[aria-expanded]]:px-0 [&_button[aria-expanded]>div:first-child]:min-w-0 [&_button[aria-expanded]>div:first-child>div]:truncate"/>
        <div className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-3">
          <div className="min-w-0">
            <p className="flex items-center gap-1 text-xs text-text-muted"><Star aria-hidden size={13} fill="currentColor"/>默认渠道</p>
            <p className="truncate text-sm font-medium" title={state.activeChannelName}>{state.activeChannelName}</p>
            {state.activeModel&&<p className="truncate text-xs text-text-secondary" title={state.activeModel}>{state.activeModel}</p>}
          </div>
          <Button variant="ghost" size="sm" className="whitespace-nowrap" onClick={()=>go('channels')}>渠道管理</Button>
        </div>
        {state.host==='rust'&&state.channels.length>1&&<label className="grid min-w-0 grid-cols-1 gap-1.5 text-sm font-medium">切换翻译渠道
          <Select aria-label="切换翻译渠道" value={state.activeChannelId}
            options={state.channels.map(item=>({value:item.id,label:item.name+' · '+(item.model||item.service)}))}
            onChange={event=>invoke('switchChannel',{id:event.target.value})}/>
        </label>}
      </section>
    </aside>
  </div>;
}

const taskColumns:ColumnDef<Task>[]=[
  {id:'filename',header:'文档',accessorKey:'filename',sortable:true,priority:'high',cell:({row})=><span className="block max-w-64 truncate" title={row.filename}>{row.filename}</span>},
  {id:'languages',header:'语言',accessorKey:'languages',sortable:true},
  {id:'status',header:'状态',accessorKey:'statusLabel',sortable:true,filterable:true,cell:({row})=><Status task={row}/>},
  {id:'progress',header:'进度',accessorFn:progressOf,sortable:true,cell:({row})=>{
    const percent=progressOf(row);
    return <span className="inline-flex items-center gap-2 tabular-nums" title={row.stage}>
      {row.status==='running'&&!row.cancelling&&<span className="w-14"><ProgressBar label={row.filename+' 翻译进度'} value={percent}/></span>}
      {percent===null?'—':percent+'%'}
    </span>;
  }},
];

type DocumentAction='previewTask'|'selectTask'|'loadTaskSource'|'selectFile';
function Tasks({state,openDocument,showCalls}:{state:State;openDocument:(action:DocumentAction,id:string)=>void;showCalls:(task:Task)=>void}) {
  const retrying=useRef(new Set<string>());
  const [pending,setPending]=useState(new Set<string>());
  const retried=new Set(state.tasks.map(row=>row.parentTaskId).filter(Boolean));
  async function retry(id:string) {
    if(retrying.current.has(id)||retried.has(id))return;
    retrying.current.add(id);
    setPending(new Set(retrying.current));
    try{await call('taskAction',{id,name:'retry'});}
    catch(e){report(e);}
    finally{retrying.current.delete(id);setPending(new Set(retrying.current));}
  }
  return <div className="grid min-w-0 grid-cols-1 gap-4">
    <div data-component="AdvancedDataTable"><AdvancedDataTable title="翻译任务" searchPlaceholder="搜索文档、语言或状态" data={state.tasks} columns={taskColumns} renderSubComponent={task=><div className="grid gap-4 p-2" data-task-id={task.id}>
      <TaskProgress task={task}/>
      <div className="flex flex-wrap gap-2">
        {(!task.legacyWeb || task.hasSource || task.kinds.some(k=>k==='dual'||k==='mono'))&&
          <Button variant="secondary" onClick={()=>openDocument('previewTask',task.id)}>预览文档</Button>}
        {task.legacyWeb&&(task.hasSource?
          <Button variant="secondary" disabled={state.importBusy} onClick={()=>openDocument('loadTaskSource',task.id)}>按当前设置载入原文</Button>:
          <span className={quiet}>原文不可用，请重新导入 PDF。</span>)}
        <Button variant="secondary" onClick={()=>showCalls(task)}>查看调用记录</Button>
        {task.status==='done'&&<Button variant="secondary" onClick={()=>openDocument('selectTask',task.id)}>查看结果与另存</Button>}
        <CancelTask key={task.id} task={task}/>
        {!task.legacyWeb&&['failed','cancelled'].includes(task.status)&&(retried.has(task.id)?
          <span className={quiet}>已重试，请查看新任务。若仍失败，请在新任务中重试。</span>:
          <Button variant="secondary" disabled={pending.has(task.id)} onClick={()=>void retry(task.id)}>{pending.has(task.id)?'正在加入队列…':'按原配置重试'}</Button>)}
        {task.status==='done'&&<div className="w-full"><FileActions task={task} compact/></div>}
      </div>
    </div>}/></div>
    <div className="flex flex-wrap gap-2"><Action name="moreHistory" disabled={!state.moreHistory}>更多历史</Action><ConfirmAction name="clearHistory" label="清除终态历史" description="将清除全部已保存、已取消和失败的任务记录，包括未加载的历史。待保存、部分保存和正在处理的任务以及已保存的文件都会保留。"/></div>
  </div>;
}

const kindLabel:Record<string,string>={dual:'双语对照',mono:'仅译文',dual_no_watermark:'双语对照（无水印）',mono_no_watermark:'仅译文（无水印）',glossary:'术语表'};
function FileActions({task,compact=false}:{task:Task;compact?:boolean}) {
  const [problem,setProblem]=useState('');
  const saved=task.savedFiles.map((file,index)=>({...file,index,staged:undefined as string|undefined})).reverse()
    .sort((a,b)=>Number(b.filename.toLowerCase().endsWith('.pdf'))-Number(a.filename.toLowerCase().endsWith('.pdf')));
  const staged=(task.stagedFiles??[]).map(file=>({...file,staged:file.kind,index:undefined}));
  const pending=task.unsavedKinds??[];
  const available=!saved.length||task.saveError?[...saved,...staged]:
    [...saved,...staged.filter(file=>pending.includes(file.staged))];
  const latest=available.find(file=>file.filename.toLowerCase().endsWith('.pdf'))??available[0];
  const files=compact?(latest?[latest]:[]):available;
  async function open(file:typeof available[number],folder:boolean){
    setProblem('');
    try{await call('openFile',{task:task.id,index:file.index,staged:file.staged,folder});}
    catch(e){setProblem(e instanceof Error?e.message:'打开失败，请另存一份。');}
  }
  return <div className="grid min-w-0 grid-cols-1 gap-2">
    {!compact&&<><WorkerStats task={task}/><WorkerWarnings task={task}/></>}
    {!!task.unplacedLines&&<Alert tone="warning">有 {task.unplacedLines} 行无法放入原位置，已保留原文。请核对译文。</Alert>}
    {task.saveError&&<Alert tone="warning">{task.saveError}</Alert>}
    {!!saved.length&&!!pending.length&&<Alert tone="warning">{pending.map(kind=>kindLabel[kind]??kind).join('、')}尚未保存。{compact?'请在文档输出中另存。':'请在下方选择要保存的文件和目录。'}</Alert>}
    {!saved.length&&<Alert tone="warning">{staged.length?'译文仍在应用暂存目录，请保存到自己的文件夹。':'此版本没有保存记录，请检查可用的输出。'}</Alert>}
    {problem&&<Alert tone="danger">{problem}</Alert>}
    {files.map(file=>{
      const table=file.filename.toLowerCase().endsWith('.csv');
      const Icon=table?FileSpreadsheet:FileText;
      return <div key={file.fullPath} className="output-file">
        <span aria-hidden="true" className={table?'table-icon':'pdf-icon'}><Icon size={18}/></span>
        <div className="min-w-0">
          <strong className="block break-all text-sm font-medium" title={file.fullPath}>
            {file.staged?'暂存 · '+kindLabel[file.staged]:'已保存 · '+file.filename}
          </strong>
          {!compact&&<p className="mt-1 select-text break-all text-xs text-text-secondary">{file.fullPath}</p>}
        </div>
        <div className="flex flex-wrap gap-2">
          <Button variant="secondary" size="sm" onClick={()=>void open(file,false)}>{file.staged?'打开暂存文件':'打开文件'}</Button>
          <Button variant="secondary" size="sm" leftIcon={<FolderOpen size={15}/>} onClick={()=>void open(file,true)}>{file.staged?'打开暂存目录':'所在目录'}</Button>
        </div>
      </div>;
    })}
  </div>;
}

function Results({state,task,exporting,onExport}:{state:State;task?:Task;exporting:string;onExport:(id:string)=>void}) {
  const [focus,setFocus]=useState('');
  const [switching,setSwitching]=useState(false);
  const [problem,setProblem]=useState('');
  useEffect(()=>{
    if(switching||!focus||task?.id!==focus)return;
    const element=document.getElementById('selected-result');
    if(!element)return;
    element.focus({preventScroll:true});
    element.scrollIntoView({block:'start'});
    setFocus('');
  },[focus,task?.id,switching]);
  async function view(id:string) {
    if(switching)return;
    setProblem('');
    setSwitching(true);
    try {await call('selectTask',{id});setFocus(id);}
    catch(e){setProblem(e instanceof Error?e.message:'无法查看所选版本');}
    finally{setSwitching(false);}
  }
  const groups=new Map<string,Task[]>();
  for(const item of state.tasks.filter(item=>item.terminal)) {
    const group=groups.get(item.articleKey);
    if(group) group.push(item);
    else groups.set(item.articleKey,[item]);
  }
  const items:DataRowItem[]=Array.from(groups,([id,tasks])=>{
    const latest=tasks[0];
    const pending=tasks.some(t=>t.status==='done'&&(!t.savedFiles.length||t.saveError||t.unsavedKinds?.length));
    return {id,user:{name:latest.articleTitle,email:latest.channelName},status:pending?'pending':latest.status==='done'?'active':latest.status==='failed'?'churned':'paused',revenue:`${tasks.length} 次`,date:latest.createdLabel};
  });
  return <div className="grid min-w-0 grid-cols-1 gap-4">
    {task?.terminal&&<section key={task.id} id="selected-result" inert={switching} aria-busy={switching} tabIndex={-1} className={sectionClass+' grid grid-cols-1 scroll-mt-24 gap-4 focus:outline-none'} aria-label="当前结果">
      <div className="flex items-center justify-between gap-2">
        <h2 className="min-w-0 break-all font-semibold">{task.filename}</h2><Status task={task}/>
      </div>
      <p className={quiet}>{task.createdLabel} · {task.languages} · {task.channelName} · 版本 {task.id.slice(-6)}</p>
      {task.error&&<Alert tone="danger">{task.error}</Alert>}
      {task.status==='done'&&<>
        <FileActions task={task}/>
        <SaveOptions saved={Boolean(task.savedFiles.length&&!task.unsavedKinds?.length&&!task.saveError)}>
        <div className="flex flex-wrap gap-4">
          <Toggle name="exportDual" label="双语对照" value={state.exportDual} disabled={!state.hasDualOutput}/>
          <Toggle name="exportMono" label="仅译文" value={state.exportMono} disabled={!state.hasMonoOutput}/>
          {state.hasDualClean&&<Toggle name="exportDualClean" label="双语对照（无水印）" value={!!state.exportDualClean}/>}
          {state.hasMonoClean&&<Toggle name="exportMonoClean" label="仅译文（无水印）" value={!!state.exportMonoClean}/>}
          {state.hasGlossaryOutput&&<Toggle name="exportGlossary" label="术语表" value={state.exportGlossary}/>}
        </div>
        <Toggle name="exportToSource" label="直接保存到源 PDF 旁边" value={state.exportToSource} disabled={!state.hasSourceDirectory}/>
        {!state.exportToSource&&<TextField name="exportDirectory" label="保存目录" value={state.exportDirectory}/>}
        <p className={quiet+' break-all'}>{state.exportToSource?'直接保存到 ':'将在以下目录按文章建文件夹 '}{state.exportDestination}</p>
        <div className="flex flex-wrap gap-2">
          <Button variant="secondary" onClick={()=>invoke('folder',{target:'export'})}>{state.exportToSource?'改用其他目录':'更改目录'}</Button>
          <Action name="defaultExport">使用默认目录</Action>
          <AsyncAction primary name="export" identity={task.id} label={exporting===task.id?'正在保存…':'保存选中结果'} busy="正在保存…" success="已保存"
            disabled={!!exporting||!state.canExport} onPending={busy=>onExport(busy?task.id:'')} onSuccess={()=>setFocus(task.id)}/>
        </div>
        </SaveOptions>
      </>}
      <Button variant="ghost" size="sm" onClick={()=>document.getElementById('version-list')?.scrollIntoView({block:'start'})}>查看全部文章记录</Button>
    </section>}
    <section id="version-list" className="grid min-w-0 scroll-mt-24 grid-cols-1 gap-3" aria-label="文章记录">
      <h2 className="font-semibold">文章记录</h2>
      {switching&&<span role="status" className={quiet}>正在切换版本…</span>}
      {problem&&<Alert tone="danger">{problem}</Alert>}
      {items.length>0?<div data-component="ExpandableDataRow"><ExpandableDataRow items={items} defaultExpandedIds={[]} renderDetails={item=>
        <div className="grid min-w-0 grid-cols-1 gap-2">{groups.get(item.id)?.map(record=>
          <div className="flex flex-wrap items-center justify-between gap-2" key={record.id}>
            <div className="min-w-0 flex-1">
              <div className="break-all text-sm font-medium">{record.createdLabel} · {record.languages} · 版本 {record.id.slice(-6)}</div>
              <div className={quiet+' truncate'} title={record.channelName}>{record.channelName}</div>
            </div>
            <Status task={record}/>
            <Button variant={task?.id===record.id?'primary':'secondary'} aria-pressed={task?.id===record.id} disabled={switching} size="sm" onClick={()=>void view(record.id)}>查看版本</Button>
          </div>)}</div>}/></div>:<Alert>完成的翻译会按文章显示在这里。</Alert>}
      <div><Action name="moreHistory" disabled={!state.moreHistory}>更多历史</Action></div>
    </section>
  </div>;
}

type ChannelExit = {page:string} | {channel:string|null};
// The host owns a single probe at a time. Scope its pending state to actual
// connection edits, never to typing in the model picker's search field.
function ProbeActions({state,disabled,testDisabled}:{state:State;disabled:boolean;testDisabled:boolean}) {
  const [pending,setPending]=useState(false);
  const [error,setError]=useState('');
  const events={
    onPending:(busy:boolean)=>{setPending(busy);if(busy)setError('');},
    onError:(error:unknown)=>setError(error instanceof Error?error.message:String(error)),
  };
  return <>
    <div data-probe-actions="" className="flex flex-wrap gap-2">
      <AsyncAction {...events} icon={<ScanSearch size={15}/>} name="discoverModels" label="探测模型" busy="探测中…" success="已获取模型" disabled={pending||disabled}/>
      <AsyncAction {...events} icon={<Radio size={15}/>} name="testChannel" label="测试渠道" busy="测试中…" success="连接成功" disabled={pending||disabled||testDisabled}/>
    </div>
    {(state.channelProbeResult||error)&&<p role="status" className={quiet}>{error||state.channelState}</p>}
  </>;
}

// Match UTF-16 limits in RustHost state::field. Do not silently truncate a
// pasted secret, or allow the host to test an older value behind the editor.
const channelLimits={channelName:80,baseUrl:4096,apiKey:8192,model:256};
type ChannelField=keyof typeof channelLimits;

function Channels({state,go,choose,changing}:{state:State;changing:boolean;go:(page:string)=>void;choose:(channel:string|null)=>void}) {
  const [connectionVersion,setConnectionVersion]=useState(0);
  const [problems,setProblems]=useState<Partial<Record<ChannelField,string>>>({});
  const revisions=useRef<Partial<Record<ChannelField,symbol>>>({});
  useEffect(()=>{
    document.activeElement?.closest('input[aria-invalid=true]')?.closest('label')?.scrollIntoView({block:'nearest'});
  },[problems]);
  useEffect(()=>{
    revisions.current={};
    setProblems({});
  },[state.selectedChannel,state.service]);
  useEffect(()=>{
    delete revisions.current.apiKey;
    setProblems(old=>old.apiKey?{...old,apiKey:undefined}:old);
  },[state.keyReset]);
  const edit=(name:ChannelField,value:string)=>{
    setConnectionVersion(n=>n+1);
    const limit=channelLimits[name];
    const problem=value.length>limit?`最多可输入 ${limit} 个字符，请修改后重试。`:
      value.includes('\0')?'输入包含无效字符，请重新填写。':undefined;
    const revision=Symbol();
    revisions.current[name]=revision;
    setProblems(old=>old[name]===problem?old:{...old,[name]:problem});
    if(problem)return;
    void field(name,value).catch(error=>{
      if(revisions.current[name]===revision)
        setProblems(old=>({...old,[name]:error instanceof Error?error.message:String(error)}));
    });
  };
  const [saveProblem,setSaveProblem]=useState('');
  const [saving,setSaving]=useState(false);
  useEffect(()=>setSaveProblem(''),[state.selectedChannel,state.keyReset,state.clearChannelKey,connectionVersion]);
  const saveEvents={
    onPending:(pending:boolean)=>{setSaving(pending);if(pending)setSaveProblem('');},
    onError:(error:unknown)=>setSaveProblem(error instanceof Error?error.message:String(error)),
  };
  const guide=state.channelGuides[state.service];
  const profile=state.channels.find(item=>item.id===state.selectedChannel);
  const active=!!profile && profile.id===state.activeChannelId;
  const needsKey=active&&guide?.key===true&&state.host==='rust';
  const removingRequiredKey=guide?.key&&state.clearChannelKey;
  const [nextService,setNextService]=useState<string>();
  const [switchBusy,setSwitchBusy]=useState(false);
  const locked=changing||saving||switchBusy;
  const invalidFields=Object.values(problems).some(Boolean);
  const saveVersion=[connectionVersion,state.service,state.clearChannelKey].join(':');
  const changeService=async(value:string,confirmed=false)=>{
    if(switchBusy)return;
    setSwitchBusy(true);
    try{
      const result=await call<{confirmSwitch?:boolean}|null>('field',{field:'service',value,confirmed});
      setNextService(result?.confirmSwitch?value:undefined);
    }catch(e){setNextService(undefined);report(e);}
    finally{setSwitchBusy(false);}
  };
  const labels:Record<string,string>={OpenAICompatible:'OpenAI 兼容服务 / 自定义网关',AliyunDashScope:'阿里云百炼',Ollama:'Ollama（本地服务）',
    TencentMechineTranslation:'腾讯云机器翻译',AzureOpenAI:'Azure OpenAI',Azure:'Azure 文本翻译',
    Zhipu:'智谱 AI',QwenMt:'通义千问翻译（Qwen-MT）',SiliconFlowFree:'硅基流动（免费）'};
  if(!state.ready)return <Alert>翻译服务就绪后可编辑模型渠道。</Alert>;
  const isQwenMt=state.service==='QwenMt';
  const models=isQwenMt?state.detectedModels.filter(id=>id.includes('qwen-mt')):state.detectedModels;
  const invalidModel=isQwenMt&&!!state.model.trim()&&!state.model.includes('qwen-mt');
  const endpointHelp:Record<string,[string,string]>={
    AzureOpenAI:['https://你的资源名.openai.azure.com','填写 Azure 资源根地址，下方模型 ID 填部署名称。程序会自动补全接口路径和 API 版本。'],
    AnythingLLM:['https://你的服务地址/api/v1/workspace/工作区标识/chat','填写该工作区的完整聊天接口地址。'],
    Dify:['https://你的服务地址/v1/workflows/run','填写工作流的完整运行地址。输入变量为 lang_in、lang_out 和 text，输出变量为 text。'],
    Xinference:['http://127.0.0.1:9997','填写服务根地址。多个模型 ID 用英文分号分隔。'],
  };
  const [endpoint,hint]=endpointHelp[state.service]??[guide?.defaultUrl||'https://你的服务地址/v1',
    guide?.defaultUrl?'留空使用 '+guide.defaultUrl:'填写服务商提供的基础地址，可粘贴完整的模型列表或对话接口地址。'];
  return <div className="grid min-w-0 grid-cols-1 gap-4"><section className={`${sectionClass} grid gap-5 md:grid-cols-[12rem_minmax(0,1fr)] md:gap-8`}>
    {nextService&&<Suspense fallback={null}>
      <SettleModal open title="切换翻译引擎？" size="sm" hideCloseButton closeOnBackdrop={false}
        description={`切换到「${labels[nextService]||nextService}」会重置地址、模型和本次密钥修改。已保存的渠道在再次保存前保持不变。`}
        onClose={()=>{if(!switchBusy)setNextService(undefined);}}
        footer={<>
          <Button variant="secondary" disabled={switchBusy} onClick={()=>setNextService(undefined)}>继续编辑</Button>
          <Button variant="destructive" disabled={switchBusy} onClick={()=>void changeService(nextService,true)}>重置并切换</Button>
        </>}/>
    </Suspense>}
    <aside className="grid min-w-0 grid-cols-1 content-start gap-2 border-b border-border pb-4 md:border-b-0 md:border-r md:pb-0 md:pr-5">
      <div className="flex items-center justify-between gap-2"><h2 className="font-semibold">我的渠道</h2><Button type="button" variant="ghost" disabled={locked} onClick={()=>choose(null)}>新建</Button></div>
      {state.channels.map(channel=><Button key={channel.id} variant={channel.id===state.selectedChannel?'secondary':'ghost'}
        className="h-auto min-w-0 justify-start py-2 [&>span]:min-w-0 [&>span]:flex-1 [&>span]:text-left"
        disabled={locked} aria-label={channel.name} aria-pressed={channel.id===state.selectedChannel} title={channel.name+' · '+channel.summary} onClick={()=>{if(channel.id!==state.selectedChannel)choose(channel.id);}}>
        <span className="flex min-w-0 items-center gap-1">
          {channel.id===state.activeChannelId&&<Star className="shrink-0" size={14} fill="currentColor" aria-label="默认渠道"/>}
          <span className="truncate">{channel.name}</span>
        </span>
        <span className="block truncate text-xs text-text-secondary">{channel.model||channel.service}</span>
      </Button>)}
      <ConfirmAction key={state.selectedChannel} identity={state.selectedChannel} name="deleteChannel" label="删除所选渠道" disabled={locked||!profile||active} title={active?'切换到其他渠道后即可删除':undefined} description={`将删除渠道「${profile?.name??''}」及其保存的配置。`}/>
    </aside>
    <fieldset className="grid min-w-0 grid-cols-1 gap-3" key={state.selectedChannel??'draft'} disabled={locked} data-invalid-draft={invalidFields||undefined}>
      <div data-channel-actions="" className="sticky top-0 z-10 -my-2 flex flex-wrap items-center justify-between gap-3 bg-surface py-2">
        <h2 className="font-semibold">{profile?'编辑渠道':'接入新渠道'}</h2>
        <div className="flex flex-wrap items-center gap-2" key={saveVersion}>
          {state.host==='rust'&&<AsyncAction {...saveEvents} name="saveProfile" label="保存渠道" busy="正在保存…" success="已保存" disabled={locked||invalidFields||invalidModel}/>}
          {profile&&!active&&<AsyncAction {...saveEvents} primary name={state.channelDirty?'saveChannel':'activateChannel'} label={state.channelDirty?'保存并切换':'切换到此渠道'} busy="正在切换…" success="已切换" disabled={locked||invalidFields||invalidModel||removingRequiredKey}/>}
          {(!profile||state.host!=='rust')&&<AsyncAction {...saveEvents} primary name="saveChannel" label="保存并使用" busy="正在保存…" success="已保存" disabled={locked||invalidFields||invalidModel}/>}
          {state.channelDirty||invalidFields?<Badge tone="warning">修改未保存</Badge>:active&&<Badge tone="success">当前使用</Badge>}
        </div>
        {saveProblem&&<div className="max-h-[22vh] w-full overflow-y-auto">
          <Alert tone="danger" className="p-2.5" dismissible onDismiss={()=>setSaveProblem('')}>{saveProblem}</Alert>
        </div>}
      </div>
      <div className="flex min-w-0 items-center gap-2 text-sm" title={state.activeChannelName+' · '+state.activeModel}>
        <Star className="shrink-0" size={15} fill="currentColor" aria-hidden/>
        <span className="shrink-0">默认模型</span><span className="truncate">{state.activeChannelName} · {state.activeModel||'引擎默认'}</span>
      </div>
      {!state.channelProbeResult&&state.channelState!==state.notice&&<p role="status" className={quiet}>{state.channelState}</p>}
      <div className="grid min-w-0 grid-cols-1 gap-3 sm:grid-cols-2">
        <TextField name="channelName" label="渠道名称" value={state.channelName} problem={problems.channelName} onEdit={value=>edit('channelName',value)}/>
        <label className="grid min-w-0 gap-1.5 text-sm font-medium">翻译引擎
          <Select aria-label="翻译引擎" value={state.service} disabled={switchBusy}
            options={state.services.map(value=>({value,label:labels[value]||value}))}
            onChange={e=>void changeService(e.target.value)}/>
        </label>
      </div>
      <section className="grid min-w-0 grid-cols-1 gap-3" aria-label="服务连接">
        {guide?.endpoint?<div className="grid gap-1.5"><TextField name="baseUrl" label="API 地址" value={state.baseUrl} placeholder={endpoint} problem={problems.baseUrl} onEdit={value=>edit('baseUrl',value)}/><p className={quiet}>{hint}</p></div>:guide?.defaultUrl&&<p className={quiet}>服务地址　{guide.defaultUrl}</p>}
        {(guide?.key || profile?.apiKeySet) && <div className="grid gap-1.5">
          {guide?.key&&<Password key={state.keyReset} saved={!!profile?.apiKeySet} clearing={state.clearChannelKey} problem={problems.apiKey} onEdit={value=>edit('apiKey',value)}/>}
          {!problems.apiKey&&<p className={quiet}>{removingRequiredKey?'点击“保存渠道”后将清除密钥。重新填写密钥后才能测试或启用此渠道。':state.apiKeyState}</p>}
          {state.service==='TencentMechineTranslation'&&<p className={quiet}>按 SecretId:SecretKey 格式填写，两项之间用英文冒号分隔。</p>}
          {profile?.apiKeySet&&<Toggle name="clearChannelKey" label="清除此渠道已存密钥" value={state.clearChannelKey} disabled={locked||needsKey}/>}
          {profile?.apiKeySet&&needsKey&&<p className={quiet}>当前使用的渠道需要密钥。要清除密钥，请先切换到其他可用渠道，再回来清除并点击“保存渠道”。</p>}
        </div>}
      </section>
      {guide?.probe && models.length>0 && <div className="min-w-0" data-component="ModelPicker"><Suspense fallback={<span className={quiet}>正在加载模型列表…</span>}><ModelPicker label="已探测的模型" variant="field" searchable value={state.model} placeholder="探测后选择模型" models={models.map(id=>({id,name:id,provider:state.service}))} onChange={id=>{if(id!==state.model||problems.model)edit('model',id);}}/></Suspense></div>}
      {guide?.model&&<TextField name="model" label="手动输入模型 ID" value={state.model} placeholder="填写服务商提供的完整模型 ID" problem={problems.model} onEdit={value=>edit('model',value)}/>}
      {isQwenMt&&<p role="status" className={invalidModel?'text-sm font-medium text-red-700 dark:text-red-300':quiet}>请选择模型 ID 中包含 qwen-mt 的翻译模型，例如 qwen-mt-plus。</p>}
      {state.service==='CLITranslator'&&<p className={quiet}>请先在本机配置文件中设置翻译命令 clitranslator_command。</p>}
      {guide?.probe&&<ProbeActions key={saveVersion+':'+state.keyReset} state={state} disabled={locked||invalidFields} testDisabled={invalidModel||removingRequiredKey||!state.model.trim()}/>}
      {!guide?.probe&&<p className={quiet}>此引擎沿用自身的翻译接口，完成翻译后可查看调用记录。</p>}
      <div className="flex flex-wrap items-center justify-between gap-3 border-t border-border pt-3"><span className={quiet}>星标渠道用于新任务，已提交的任务沿用原配置。</span><Button size="sm" variant="ghost" onClick={()=>go('calls')}>查看调用记录</Button></div>
    </fieldset>
  </section></div>;
}

function SaveOptions({saved,children}:{saved:boolean;children:ReactNode}) {
  if(!saved)return <><h3 className="border-t border-border pt-4 text-sm font-semibold">保存译文</h3>{children}</>;
  return <SmoothAccordion items={[{id:'save',title:'另存一份',content:<div className="grid min-w-0 grid-cols-1 gap-4">{children}</div>}]}/>;
}

function TranslationOptions({state}:{state:State}) {
  const [advanced,setAdvanced]=useState(false);
  const [prompt,setPrompt]=useState(state.customPrompt??'');
  const [editing,setEditing]=useState(false);
  useEffect(()=>{if(!editing)setPrompt(state.customPrompt??'');},[editing,state.customPrompt]);
  return <section className={sectionClass+' grid min-w-0 gap-4'}>
    <div className="flex items-center justify-between gap-2">
      <h2 className="font-semibold">翻译与排版</h2>
      <Button variant="secondary" disabled={!state.ready} onClick={()=>setAdvanced(true)}>高级翻译设置</Button>
    </div>
    {advanced&&<Suspense fallback={null}><AdvancedSettings guides={state.channelGuides} onClose={()=>setAdvanced(false)}/></Suspense>}
    <div className="grid min-w-0 grid-cols-1 gap-x-6 gap-y-4 min-[740px]:grid-cols-2">
      <div className="grid min-w-0 content-start gap-3">
        <Pick name="primaryFont" label="译文主字体" value={state.primaryFont??'auto'} options={[
          {code:'auto',label:'跟随原文'},{code:'sans-serif',label:'无衬线体'},{code:'serif',label:'衬线体'},{code:'script',label:'手写体或斜体'}
        ]}/>
        <Toggle name="translateTables" label="翻译表格文字" value={state.translateTables!==false}/>
        <Toggle name="plainText" label="关闭富文本样式" value={!!state.enhanceCompatibility||!!state.plainText} disabled={state.enhanceCompatibility}/>
        {state.enhanceCompatibility&&<p className={quiet}>高级设置已启用增强兼容性，富文本样式已关闭。停用后恢复原选项。</p>}
        <Toggle name="splitShortLines" label="将短行拆为独立段落" value={!!state.splitShortLines}/>
        <Toggle name="ignoreCache" label="跳过翻译和术语缓存" value={!!state.ignoreCache}/>
      </div>
      <div className="grid min-w-0 content-start gap-3">
        <label className="grid gap-1.5 text-sm font-medium">自定义系统提示词
          <textarea value={prompt} maxLength={16384} rows={4} placeholder="留空使用默认提示词" className="min-h-24 resize-y rounded-xl border border-border bg-surface-raised px-3 py-2 text-sm font-normal text-text-primary"
            onFocus={()=>setEditing(true)} onBlur={()=>setEditing(false)} onChange={event=>{
              setPrompt(event.target.value);invoke('field',{field:'customPrompt',value:event.target.value});
            }}/>
        </label>
        <Toggle name="imageOcr" label="识别 PDF 中的图片文字" value={!!state.imageOcr} disabled={!state.ocrReady&&!state.imageOcr}/>
        {state.ocrReady?<p className={quiet}>扫描页会自动识别。开启后还会尝试翻译普通页面上的图片文字。</p>:
          <div className="flex flex-wrap items-center gap-2"><Action name="prepareOcr" disabled={!state.ready}>准备 OCR 模型</Action><span className={quiet}>扫描件需要约 31 MB 额外资源</span></div>}
      </div>
    </div>
  </section>;
}

function Settings({state}:{state:State}) {
  // The host rejects fields over eight UTF-16 units before changing its draft.
  // Keep these values visible for correction and never save the preceding value.
  const [tooLong,setTooLong]=useState({qps:false,poolSize:false});
  const editLimit=(name:'qps'|'poolSize',value:string)=>{
    const invalid=value.length>8;
    setTooLong(previous=>previous[name]===invalid?previous:{...previous,[name]:invalid});
    if(!invalid)invoke('field',{field:name,value});
  };
  const [details,setDetails]=useState(false);
  const [issue,setIssue]=useState<{name:string;value:string;message:string}>();
  function saveFailed(error:unknown){
    const message=error instanceof Error?error.message:String(error);
    const name=message.startsWith('QPS')?'qps':message.startsWith('并发数')?'poolSize':'';
    setIssue({name,value:name?state[name]??'':'',message});
    if(name)requestAnimationFrame(()=>{
      const input=document.getElementById('field-'+name);
      input?.focus({preventScroll:true});
      input?.scrollIntoView({block:'center'});
    });
  }
  useEffect(()=>{
    if((issue?.name==='qps'&&issue.value!==state.qps)||(issue?.name==='poolSize'&&issue.value!==state.poolSize))setIssue(undefined);
  },[issue,state.qps,state.poolSize]);
  const resources=<><p className={quiet}>{state.effectivePolicy}</p><Alert>{state.assetsState}</Alert><ProgressBar value={state.assetsProgress} label="翻译资源进度"/><div className="flex flex-wrap gap-2"><Action name="prepareAssets">准备 / 重试资源</Action><Action name="cancelAssets">取消准备</Action><Action name="restart">重试启动服务</Action></div></>;
  return <div className="grid min-w-0 grid-cols-1 gap-4"><section className={`${sectionClass} grid gap-4`}><h2 className="font-semibold">保存与数据</h2><TextField name="saveDirectory" label="默认保存目录" value={state.saveDirectory}/><Toggle name={state.host==='rust'?'defaultToSource':'useSourceDirectory'} label="默认保存到源 PDF 旁边" value={state.defaultToSource??state.useSourceDirectory}/><div className="flex flex-wrap gap-2"><Button variant="secondary" onClick={()=>invoke('folder',{target:'default'})}>选择目录</Button><Action name="saveDirectory">保存目录与方式</Action><Button variant="ghost" onClick={()=>setDetails(true)}>数据与维护</Button></div>{state.host==='rust'&&<p className={quiet+' break-all'}>已生效的保存位置　{state.savedToSource?'源 PDF 旁边':state.defaultDirectory}</p>}</section>
  <div className="grid min-w-0 grid-cols-1 gap-4 min-[900px]:grid-cols-2">  <section className={`${sectionClass} grid content-start gap-4`}><h2 className="font-semibold">资源与性能</h2><div className="grid min-w-0 grid-cols-1 gap-4 sm:max-[900px]:grid-cols-2"><Pick name="tier" label="运行档位" value={state.tier} options={state.tiers}/><TextField onEdit={value=>editLimit('qps',value)} problem={tooLong.qps?'QPS 需为 1–1000 的整数。':issue?.name==='qps'?issue.message:undefined} name="qps" label="每秒请求上限" value={state.qps}/>{state.host==='rust'&&<TextField onEdit={value=>editLimit('poolSize',value)} problem={tooLong.poolSize?'并发数应为 1–1024 的整数，留空使用默认值。':issue?.name==='poolSize'?issue.message:undefined} name="poolSize" label="翻译并发上限" value={state.poolSize??''} placeholder="由运行档位决定"/>}</div>{(!state.assetsReady||!state.ready)?resources:<p className={quiet}>{state.effectivePolicy}</p>}</section>
  <section className={`${sectionClass} grid gap-4`}><h2 className="font-semibold">外观与更新</h2><Pick name="theme" label="应用主题" value={state.theme} options={state.themes}/><Toggle name="reduceMotion" label="减少动效" value={state.reduceMotion}/>{state.supportsUpdates!==false&&<Toggle name="autoCheckUpdates" label="启动时检查更新" value={state.autoCheckUpdates}/>}<p className={quiet}>{state.updateState}</p><div className="flex flex-wrap gap-2">{state.supportsUpdates!==false&&<Action name="checkUpdate" disabled={state.canInstallUpdate}>检查更新</Action>}{state.canDownloadUpdate&&<Action name="downloadUpdate">下载更新</Action>}{state.canInstallUpdate&&<Action name="installUpdate" disabled={state.importBusy}>退出并安装更新</Action>}</div></section></div>
  {state.host==='rust'&&<TranslationOptions state={state}/>}
  <div className="flex flex-wrap items-center justify-between gap-3">
    {issue&&!issue.name&&<div className="w-full"><Alert tone="danger">{issue.message}</Alert></div>}
    <AsyncAction onError={saveFailed} onSuccess={()=>setIssue(undefined)} name="saveSettings" label="保存设置" busy="正在保存…" success="已保存" disabled={!state.ready||tooLong.qps||tooLong.poolSize}/>
    {state.host==='rust' ? <span className={quiet}>{state.versionDescription}</span> : <Action name="showNativeInterface" variant="ghost">切换到原生界面</Action>}
  </div>
  {state.host==='rust'&&<section className={sectionClass+' grid gap-2'}>
    <h2 className="font-semibold">我们的贡献</h2>
    <p className="text-sm font-medium">zrws / PDFMathTranslate-next · Windows Rust 桌面版</p>
    <p className={quiet}>我们把文档翻译迁入独立的 Rust 工作进程，通过分页读取、分块渲染和复用字体资源降低内存占用，并改进公式与链接的保留方式。</p>
    <p className={quiet}>我们将七个工作页面接入本机服务，串联渠道测试、批量翻译、术语复用、用量查询和译文预览。常规安装无需 Python。</p>
    <h2 className="mt-3 font-semibold">开源与致谢</h2>
    <p className={quiet}>本项目基于 PDFMathTranslate-next，参考 BabelDOC 的排版与公式处理，按 AGPL-3.0 开源。</p>
    <p className={quiet}>PDF 内核改编自 Snowyyyyyy1/brayer（MIT 或 Apache-2.0）。桌面页面使用 Surajmaurya1/easyui（MIT）组件，由 React 和 WebView2 显示。</p>
    <p className={quiet}>项目仓库　github.com/zrws/PDFMathTranslate-next</p>
    <p className={quiet}>详见仓库 SOURCES.md 和程序目录中的 THIRD_PARTY_NOTICES.md。</p>
  </section>}
  {details&&<Suspense fallback={null}><SettleModal open onClose={()=>setDetails(false)} title="数据与维护" size="lg">
    <div className="grid max-h-[60vh] min-w-0 grid-cols-1 gap-4 overflow-y-auto wrap-anywhere">
      <p>应用数据目录　{state.dataDirectory}</p>
      <div className="flex flex-wrap gap-2"><Action name="resume">重试待同步操作</Action><Action name="dismissPending" variant="ghost">清除待同步记录</Action></div>
      {resources}
    </div>
  </SettleModal></Suspense>}
  </div>;
}

function Password({saved,clearing,problem,onEdit}:{saved:boolean;clearing:boolean;problem?:string;onEdit:(value:string)=>void}) {
  return <label className="grid gap-1.5 text-sm font-medium">API 密钥
    <Input type="password" aria-label="API 密钥" disabled={clearing} placeholder={clearing?"取消清除后可输入新密钥":saved?"输入新密钥":"粘贴此服务商的 API 密钥"}
      autoComplete="off" error={problem} aria-invalid={!!problem} aria-describedby={problem?'issue-apiKey':undefined} onChange={event=>onEdit(event.target.value)}/>
    {problem&&<span id="issue-apiKey" role="alert" className="text-xs text-rose-700 dark:text-rose-300">{problem}</span>}
  </label>;
}

type GlossaryRow=State['glossaryRows'][number];
function glossaryColumn(id:keyof GlossaryRow,header:string):ColumnDef<GlossaryRow> {
  return {id,header,accessorKey:id,sortable:true,cell:({row})=>
    <span title={row[id]} className="block max-w-56 whitespace-normal wrap-anywhere">{row[id]}</span>};
}
const glossaryColumns=[glossaryColumn('source','原文术语'),glossaryColumn('target','译文术语'),glossaryColumn('file','来源文件')];
const editableGlossaryColumns:ColumnDef<GlossaryRow>[]=[...glossaryColumns.map(col=>({...col, sortable:false})),{
  id:'remove',header:'操作',cell:({row})=>
    <ConfirmAction key={row.rowKey} disabled={!row.rowKey} name="deleteGlossary" label="删除" entry={row} description={`从 ${row.file} 移除原文为「${row.source}」的所有术语。已提交的任务不受影响。`}/>
}];
function Glossary({state}:{state:State}) {
  const busy=useRef(false);
  const [progress,setProgress]=useState('');
  const pending=!!progress;
  const query=state.glossaryQuery??'';
  // A null draft follows the host. Keep later keystrokes across a slow search.
  const [draft,setDraft]=useState<string|null>(null);
  const search=draft??query;
  const size=state.glossaryPageSize??25;
  const total=state.glossaryTotal??state.glossaryRows.length;
  const page=Math.floor((state.glossaryOffset??0)/size)+1;
  const pages=Math.max(1,Math.ceil(total/size));
  async function load(next:number|'import',q?:string) {
    if(busy.current)return;
    busy.current=true;
    setProgress(next==='import'?'正在导入…':'正在检索…');
    try {
      if(next==='import')await call('browseGlossary');
      else {
        await call('loadGlossary',{q:(q??query).trim(),offset:(next-1)*size});
        if(q!==undefined)setDraft(current=>current===draft?null:current);
      }
    }
    catch(e){report(e);}
    finally {busy.current=false;setProgress('');}
  }
  return <div className="grid min-w-0 grid-cols-1 gap-4">
    <div className="flex flex-wrap gap-2">
      <Button variant="primary" disabled={pending} onClick={()=>void load('import')}>导入术语表</Button>
      <Button variant="secondary" disabled={pending} onClick={()=>void load(page)}>刷新</Button>
    </div>
    {state.host==='rust'?<>
      <form className="flex flex-wrap items-center gap-2" onSubmit={e=>{e.preventDefault();void load(1,search);}}>
        <div className="min-w-44 grow"><Input type="search" maxLength={256} value={search} aria-label="搜索术语" placeholder="搜索原文、译文或文件名" onChange={e=>setDraft(e.target.value)}/></div>
        <Button variant="secondary" type="submit" disabled={pending}>搜索</Button>
        {(query||search)&&<Button variant="ghost" type="button" disabled={pending} onClick={()=>void load(1,'')}>清除搜索</Button>}
      </form>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="text-sm" role="status">{progress||((query?'匹配 ':'共 ')+total+' 条术语')}{!pending&&search.trim()!==query&&' · 按回车更新结果'}</span>
        <form className="flex items-center gap-2 text-sm" aria-label="术语分页" onSubmit={e=>{
          e.preventDefault();
          const next=Number(new FormData(e.currentTarget).get('page'));
          if(Number.isInteger(next)&&next>=1&&next<=pages)void load(next);
        }}>
          <Button type="button" size="icon" variant="secondary" disabled={pending||page<=1} aria-label="上一页" onClick={()=>void load(page-1)}><ChevronLeft size={16}/></Button>
          <input key={JSON.stringify([page,pages,query])} disabled={pending} name="page" aria-label="跳至术语页" className="w-20 rounded-lg border border-border bg-surface py-1.5 pl-2 text-center" type="number" required min={1} max={pages} defaultValue={page} onBlur={e=>{if(!e.target.valueAsNumber)e.target.value=String(page);}}/>
          <span>/ {pages} 页</span>
          <Button type="submit" variant="secondary" disabled={pending}>跳转</Button>
          <Button type="button" size="icon" variant="secondary" disabled={pending||page>=pages} aria-label="下一页" onClick={()=>void load(page+1)}><ChevronRight size={16}/></Button>
        </form>
      </div>
      <DataTable key={JSON.stringify([page,query])} data={state.glossaryRows} getRowId={(row,index)=>row.rowKey??'readonly-'+index} columns={editableGlossaryColumns} defaultPageSize={size}>
        <DataTableContent selectable={false}/>
      </DataTable>
    </>:<AdvancedDataTable title="术语表" searchPlaceholder="搜索术语" data={state.glossaryRows} columns={glossaryColumns}/>}
  </div>;
}

function App() {
  const previewSelection=useRef<PreviewSelection|null>(null);
  const [focusPreview,setFocusPreview]=useState('');
  const [state,setState]=useState<State>();
  const [page,setPage]=useState('workbench');
  // Keep in-flight writes disabled even if their buttons unmount during navigation.
  const [exporting,setExporting]=useState('');
  const [submitting,setSubmitting]=useState(false);
  const systemReducedMotion=useSystemMotionReduced();
  const reduced=!!state?.reduceMotion||systemReducedMotion;
  useLayoutEffect(()=>{
    document.documentElement.toggleAttribute('data-reduce-motion', reduced);
  },[reduced]);
  const [dismissedNotice,setDismissedNotice]=useState('');
  useEffect(()=>setDismissedNotice(''),[state?.notice]);
  const [callTask,setCallTask]=useState<Task>();
  const [error,setError]=useState('');
  useEffect(()=>{connect(setState);const listener=(event:Event)=>setError((event as CustomEvent<string>).detail);window.addEventListener('desktop-error',listener);return()=>window.removeEventListener('desktop-error',listener);},[]);
  useEffect(()=>{if(state?.importBusy)setError('');},[state?.importBusy]);
  useLayoutEffect(()=>{document.documentElement.classList.toggle('dark',Boolean(state?.dark));},[state?.dark]);
  const [leavePage,setLeavePage]=useState<ChannelExit|null>(null);
  const leaving=useRef(false);
  const [discardBusy,setDiscardBusy]=useState(false);
  // A slow host response must not override a more recent navigation or file choice.
  const navigationId=useRef(0);
  const navigate=(next:string)=>{
    ++navigationId.current;
    setFocusPreview('');
    document.querySelector('[data-page-scroll]')?.scrollTo(0,0);
    if(next!==page)setDismissedNotice(state?.notice??'');
    setCallTask(undefined);
    setPage(next);setError('');
    if(next==='glossary')invoke('loadGlossary');
  };
  const chooseChannel=async(id:string|null)=>{
    if(id===null)await command('newChannel');
    else await call('selectChannel',{id});
    setError('');
    document.querySelector('[data-page-scroll]')?.scrollTo(0,0);
  };
  const leaveChannels=async(next:ChannelExit,confirmed:boolean)=>{
    if(leaving.current)return;
    // Rejected local input (in particular an oversized key) was never sent to Rust.
    if(!confirmed&&document.querySelector('[data-page=channels] [data-invalid-draft]')){
      setLeavePage(next);
      return;
    }
    leaving.current=true;
    setDiscardBusy(true);
    try {
      const reply=await call<{unsaved?:boolean}>('discardCredential',{leaving:true,confirmed});
      if(reply?.unsaved){setLeavePage(next);return;}
      setLeavePage(null);
      if('page' in next)navigate(next.page);
      else await chooseChannel(next.channel);
    } catch(error){setLeavePage(null);report(error);}
    finally{leaving.current=false;setDiscardBusy(false);}
  };
  const go=(next:string)=>{
    if(page==='channels'&&next!==page){
      if(state?.host==='rust'){void leaveChannels({page:next},false);return;}
      invoke('discardCredential');
    }
    navigate(next);
  };
  const openDocument=(action:DocumentAction,id:string)=>{
    const ticket=++navigationId.current;
    const trigger=document.activeElement;
    setFocusPreview('');
    void call(action,{id}).then(()=>{
      if(ticket!==navigationId.current)return;
      if(action==='selectFile'){
        if(document.activeElement!==trigger&&document.activeElement!==document.body)return;
      }else navigate(action==='selectTask'?'results':'workbench');
      if(action==='previewTask'||action==='selectFile')setFocusPreview(id);
    }).catch(error=>{if(ticket===navigationId.current)report(error);});
  };
  const preview=(id:string)=>openDocument('selectFile',id);
  const task=state?.tasks.find(x=>x.id===state.selectedTask);
  const maximized=useMaximized(state?.host==='rust');
  const firstResult=state?.tasks.find(x=>x.status==='done')?.id??state?.tasks.find(x=>x.terminal)?.id;
  useEffect(()=>{
    if(page==='results'&&!task?.terminal&&firstResult)invoke('selectTask',{id:firstResult});
  },[page,task?.terminal,firstResult]);
  if(!state)return <main className="grid h-dvh place-items-center bg-background text-text-primary"><Alert>正在连接本机翻译工作区…</Alert></main>;
  const pending=state.files[0];
  const historyPreview=!!pending&&!state.files.some(f=>f.id===state.selectedFile);
  const missingFormat=!state.dual&&!state.mono;
  const title=navigation.find(item=>item.id===page)?.label;
  const showNotice=state.notice && !(task?.terminal && /^已加入 \d+ 份任务/.test(state.notice)) && state.notice!==dismissedNotice && state.notice!=='导入 PDF，确认语言和保存目录后开始翻译。' && !/^本次导入 .*份，失败 0 份；/.test(state.notice);
  const busy=state.tasks.some(row=>!row.terminal);
  const links=navigation.map(item=>({...item,
    icon:item.id==='tasks'&&busy?<span className="relative" aria-hidden>{item.icon}<span className="task-dot"/></span>:item.icon,
    href:'#'+item.id,onClick:(e:React.MouseEvent)=>{e.preventDefault();go(item.id);}}));
  return <MotionConfig reducedMotion={reduced?'always':'never'} skipAnimations={reduced}>
    <div data-motion={reduced?'reduced':'standard'} className="flex h-dvh flex-col overflow-hidden bg-linear-to-br from-sky-100 via-slate-50 to-white font-sans text-text-primary dark:from-slate-900 dark:via-zinc-950 dark:to-zinc-950">
    {leavePage&&<Suspense fallback={null}>
      <SettleModal open title="渠道修改尚未保存" size="sm" hideCloseButton closeOnBackdrop={false}
        description="继续操作会放弃本次渠道修改，包括尚未保存的密钥。新任务将继续使用已保存的默认渠道。"
        onClose={()=>{if(!discardBusy)setLeavePage(null);}}
        footer={<>
          <Button variant="secondary" disabled={discardBusy} onClick={()=>setLeavePage(null)}>继续编辑</Button>
          <Button variant="destructive" isLoading={discardBusy} disabled={discardBusy} onClick={()=>void leaveChannels(leavePage,true)}>{'page' in leavePage?'放弃并离开':leavePage.channel===null?'放弃并新建':'放弃并切换'}</Button>
        </>}/>
    </Suspense>}
    {state.host==='rust'&&!maximized&&<ResizeEdges/>}
    <GlassNavbar sticky={false} className={`relative h-[78px] shrink-0 ${state.host==='rust'?'[app-region:drag] [&_a]:[app-region:no-drag] [&_button]:[app-region:no-drag]':''}`}
      activeId={page} items={links} brandHref="#workbench" onBrandClick={e=>{e.preventDefault();go('workbench');}}
      brand={<span className="flex items-center gap-2.5"><img src={appMark} alt="" width={28} height={28} className="shrink-0"/><span className="hidden font-semibold tracking-tight xl:inline">PDFMathTranslate</span></span>}
      cta={<div className="flex shrink-0 items-center gap-1.5">
        <Button title={state.dark?'切换浅色':'切换深色'} variant="ghost" size="icon" aria-label={state.dark?'切换浅色':'切换深色'} onClick={()=>void command('toggleTheme').catch(report)}>{state.dark?<Sun size={17}/>:<Moon size={17}/>}</Button>
        {state.host==='rust'&&<WindowControls maximized={maximized}/>}
      </div>}/>
    <div data-page-scroll="" className="relative min-h-0 flex-1 overflow-y-auto">
    <main key={page} data-page={page} className="mx-auto w-full max-w-6xl px-5 pb-12 sm:px-8 lg:px-10">
      <header className="flex flex-wrap items-center justify-between gap-4 pb-5 pt-7 sm:pb-6 sm:pt-10">
        <h1 className="shrink-0 text-3xl font-semibold tracking-tight sm:text-4xl">{title}</h1>
        {page==='workbench'&&<div className="flex flex-wrap justify-end gap-2">
          <Button variant="secondary" className="min-[900px]:hidden" leftIcon={<SettingsIcon size={16}/>} aria-controls="translation-options" onClick={()=>{
            const options=document.getElementById('translation-options');
            options?.focus({preventScroll:true});
            options?.scrollIntoView({behavior:reduced?'instant':'smooth',block:'start'});
          }}>翻译设置</Button>
          {historyPreview?
            <Button disabled={state.importBusy} onClick={()=>preview(pending.id)}>返回待译文档</Button>:
            <div className="flex min-w-0 flex-wrap items-center justify-end gap-2">
              {state.files.length===1&&<span className="max-w-[min(28vw,18rem)] truncate text-xs text-text-secondary" title={pending.filename}>待译 · {pending.filename}</span>}
              <AsyncAction key={state.files.length?'ready':'empty'} name="submit" primary icon={<ArrowRight size={16}/>} label={submitting?'正在加入队列…':state.submitLabel} busy="正在加入队列…" success="已加入队列" onPending={setSubmitting} disabled={submitting||missingFormat||state.optionsDirty||!state.canSubmit}/>
            </div>}
        </div>}
      </header>
      <motion.div initial={reduced?false:{opacity:0,y:5}} animate={{opacity:1,y:0}} transition={reduced?{duration:0}:motionTransitions.easeFast} className="grid min-w-0 grid-cols-1 gap-4 wrap-anywhere">
        {page==='workbench'&&historyPreview&&<Alert>正在查看历史记录。待译列表中还有 {state.files.length} 份文档，请返回待译文档后再提交。</Alert>}
        {page==='workbench'&&missingFormat&&<Alert tone="warning" action={
          <Button size="sm" variant="secondary" onClick={()=>invoke('field',{field:'dual',value:true})}>恢复双语对照</Button>
        }>至少选择一种 PDF 输出。请在“页码与输出”中开启“双语对照”或“仅译文”。</Alert>}
        {error&&<Alert tone="danger" key={error} dismissible onDismiss={()=>setError('')}>{error}</Alert>}
        {(!state.ready||state.syncState!=='进度实时同步')&&<Alert>{state.serviceState} · {state.ready&&state.syncState==='等待服务'?'正在连接进度通知…':state.syncState}</Alert>}
        {state.ready&&state.optionsDirty&&(page==='workbench'||page==='settings')&&
          <Alert tone="warning" action={page==='workbench'?
            <Button variant="secondary" size="sm" onClick={()=>go('settings')}>前往设置</Button>:
            <Button variant="secondary" size="sm" onClick={()=>void command('restoreJobOptions').catch(report)}>还原这几项</Button>}>
            运行档位、请求速率、并发数、译文主字体或提示词已有更改。请在设置底部保存，或还原这几项，再提交新任务。
          </Alert>}
        {state.ready&&['workbench','tasks','settings'].includes(page)&&state.layoutMode&&state.layoutMode!=='local'&&
          <Alert tone="warning" action={page!=='settings'&&<Button variant="secondary" size="sm" onClick={()=>go('settings')}>设置</Button>}>
            {state.layoutMode==='remote'?'当前为远程排版，翻译时会向排版服务发送页面图片。可在高级翻译设置中清空地址，恢复本机排版。'
              :'远程排版地址无效，已隐藏并停用。请在高级翻译设置中重新填写，或留空保存以清除。'}
          </Alert>}
        {showNotice&&<Alert key={state.notice} className="wrap-anywhere" dismissible onDismiss={()=>setDismissedNotice(state.notice)}>{state.notice}</Alert>}
        <Suspense fallback={<p role="status" className={quiet}>正在加载…</p>}>
          {page==='workbench'&&<Workbench state={state} task={task} go={go} memory={previewSelection} intent={{target:focusPreview,select:preview,clear:()=>setFocusPreview('')}}/>}
          {page==='tasks'&&<Tasks state={state} openDocument={openDocument} showCalls={task=>{go('calls');setCallTask(task);}}/>}
          {page==='results'&&<Results state={state} task={task} exporting={exporting} onExport={setExporting}/>}
          {page==='channels'&&<Channels state={state} go={go} changing={discardBusy} choose={channel=>{
            if(state.host==='rust')void leaveChannels({channel},false);
            else void chooseChannel(channel).catch(report);
          }}/>}
          {page==='calls'&&<CallHistory key={callTask?.id??'all'} taskId={callTask?.id??''} filename={callTask?.filename??''} running={state.tasks.some(t=>t.status==='running'&&(!callTask||t.id===callTask.id))} onClear={()=>setCallTask(undefined)}/>}
          {page==='settings'&&<Settings state={state}/>}
          {page==='glossary'&&<Glossary state={state}/>}
        </Suspense>
      </motion.div>
    </main>
    </div>
  </div></MotionConfig>;
}

createRoot(document.getElementById('root')!).render(<App/>);
