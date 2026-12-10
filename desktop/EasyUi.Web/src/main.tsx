import { useEffect, useState, type ReactNode } from 'react';
import { createRoot } from 'react-dom/client';
import { MotionConfig } from 'framer-motion';
import { BookOpen, FileText, Files, ListChecks, Settings as SettingsIcon, PanelsTopLeft, Plus, FolderOpen, ArrowRight, ChevronLeft, ChevronRight, Save, Trash2, Moon, Sun } from 'lucide-react';
import { Sidebar, type SidebarSection } from './components/ui/sidebar';
import { AnimatedFileUpload } from './components/ui/AnimatedFileUpload';
import { AdvancedDataTable, type ColumnDef } from './components/ui/AdvancedDataTable';
import { ExpandableDataRow, type DataRowItem } from './components/ui/ExpandableDataRow';
import { ModelPicker } from './components/ui/ModelPicker';
import { MorphingButton } from './components/ui/MorphingButton';
import { Stepper } from './components/ui/stepper';
import { Button } from './components/ui/Button';
import { Badge } from './components/ui/badge';
import { Alert } from './components/ui/alert';
import { Input, Select } from './components/ui/Form';
import { StretchSwitch } from './components/ui/StretchSwitch';
import { call, connect, upload, type State, type Task, type Choice } from './bridge';
import './styles/entry.css';

const navigation:SidebarSection[]=[{title:'工作区',items:[
  {id:'workbench',label:'翻译工作台',icon:<PanelsTopLeft size={17}/>},
  {id:'results',label:'文档输出',icon:<Files size={17}/>},
  {id:'glossary',label:'术语表',icon:<BookOpen size={17}/>},
  {id:'tasks',label:'任务队列',icon:<ListChecks size={17}/>},
  {id:'settings',label:'设置',icon:<SettingsIcon size={17}/>},
]}];

const sectionClass='rounded-xl border border-border bg-surface p-4';
const quiet='text-sm text-text-secondary';
const command=(name:string)=>call<{success:boolean}|null>('command',{name});
const field=(name:string,value:string|boolean)=>call('field',{field:name,value});

function Action({name,children,disabled,variant='secondary'}:{name:string;children:ReactNode;disabled?:boolean;variant?:'secondary'|'ghost'|'primary'}) {
  return <Button type="button" variant={variant} disabled={disabled} onClick={()=>void command(name).catch(report)}>{children}</Button>;
}

function report(error:unknown) {window.dispatchEvent(new CustomEvent('desktop-error',{detail:error instanceof Error?error.message:String(error)}));}
function invoke(action:string,data?:object) {void call(action,data).catch(report);}

function AsyncAction({name,label,busy,success,disabled}:{name:string;label:string;busy:string;success:string;disabled?:boolean}) {
  const [status,setStatus]=useState<'idle'|'loading'|'success'|'error'>('idle');
  useEffect(()=>{if(status==='success'||status==='error'){const timer=window.setTimeout(()=>setStatus('idle'),1700);return()=>clearTimeout(timer);}},[status]);
  return <MorphingButton type="button" variant="primary" status={status} idleText={label} loadingText={busy} successText={success} errorText="操作未完成" disabled={disabled||status==='loading'} onClick={async()=>{
    setStatus('loading');
    try{const result=await command(name);setStatus(result?.success===false?'error':'success');}
    catch(error){setStatus('error');report(error);}
  }}/>;
}

function TextField({name,label,value,placeholder,type='text'}:{name:string;label:string;value:string;placeholder?:string;type?:'text'|'password'}) {
  const [text,setText]=useState(value);
  const [editing,setEditing]=useState(false);
  useEffect(()=>{if(!editing)setText(value);},[value,editing]);
  return <label className="grid min-w-0 gap-1.5 text-sm font-medium">{label}<Input aria-label={label} type={type} value={text} placeholder={placeholder} onFocus={()=>setEditing(true)} onBlur={()=>setEditing(false)} onChange={event=>{
    setText(event.target.value);invoke('field',{field:name,value:event.target.value});
  }}/></label>;
}

function Pick({name,label,value,options}:{name:string;label:string;value:string|null;options:Choice[]}) {
  return <label className="grid min-w-0 gap-1.5 text-sm font-medium">{label}<Select aria-label={label} value={value??''} options={options.map(({code,label})=>({value:code,label}))} onChange={event=>invoke('field',{field:name,value:event.target.value})}/></label>;
}

function Toggle({name,label,value,disabled}:{name:string;label:string;value:boolean;disabled?:boolean}) {
  return <StretchSwitch checked={value} label={label} disabled={disabled} onChange={next=>invoke('field',{field:name,value:next})}/>;
}

function Status({task}:{task:Task}) {
  return <Badge tone={task.status==='done'?'success':task.status==='failed'?'danger':task.status==='cancelled'?'warning':'neutral'}>{task.statusLabel}</Badge>;
}

function TaskProgress({task}:{task:Task}) {
  const active=task.status==='done'?4:task.status==='queued'?-1:task.phase==='finalizing'?2:task.phase==='running'?1:0;
  return <div className="grid gap-3">
    <div className="flex items-center justify-between gap-3"><strong className="min-w-0 truncate" title={task.filename}>{task.filename}</strong><Status task={task}/></div>
    <Stepper current={active} steps={[{title:'准备'},{title:'翻译'},{title:'整理'},{title:'完成'}]}/>
    <div className="flex justify-between gap-3 text-xs text-text-secondary"><span>{task.error||task.stage}</span><span>{Math.round(task.progress)}%</span></div>
    <progress className="h-1.5 w-full accent-[var(--accent)]" value={task.progress} max={100} aria-label="翻译进度"/>
  </div>;
}

function Preview({state,task}:{state:State;task?:Task}) {
  const [page,setPage]=useState(1);
  const [output,setOutput]=useState(false);
  const [frame,setFrame]=useState<{image:string;page:number;pages:number}|null>(null);
  const [error,setError]=useState('');
  const [pageInput,setPageInput]=useState('1');
  const identity=output?task?.id:(state.selectedFile||task?.id);
  const valid=Boolean(identity&&(!output||task?.status==='done'));
  useEffect(()=>{setPage(1);},[identity,output]);
  useEffect(()=>{setPageInput(String(frame?.page??page));},[page,frame?.page]);
  useEffect(()=>{
    let cancelled=false;setFrame(null);setError('');
    if(valid) void call<{image:string;page:number;pages:number}|null>('preview',{page,output}).then(value=>{if(!cancelled)setFrame(value);}).catch(()=>{if(!cancelled)setError('暂时无法预览这一页。');});
    return()=>{cancelled=true;};
  },[valid,identity,page,output]);
  return <section className={`${sectionClass} grid min-w-0 gap-3`}>
    <div className="flex items-center justify-between gap-2"><h2 className="font-semibold">文档预览</h2><StretchSwitch checked={output} onChange={setOutput} label="译文"/></div>
    <div className="grid min-h-64 max-h-[52vh] place-items-center overflow-auto rounded-lg bg-surface-raised">
      {frame?<img className="w-full self-start" src={frame.image} alt={`PDF 第 ${frame.page} 页`}/>:<div className="grid place-items-center gap-3 px-3 py-12 text-sm text-text-secondary"><FileText size={30}/>{error||(valid?'正在读取预览…':output?'请选择已完成的任务':'添加 PDF 后可预览')}</div>}
    </div>
    <form className="flex items-center justify-center gap-2" onSubmit={event=>{
      event.preventDefault();
      if(!frame)return;
      const requested=/^\d+$/.test(pageInput)?Number(pageInput):frame.page;
      const next=Math.max(1,Math.min(requested,frame.pages));
      setPageInput(String(next));setPage(next);
    }}>
      <Button type="button" size="icon" variant="secondary" aria-label="上一页" disabled={!frame||frame.page<=1} onClick={()=>setPage(frame!.page-1)}><ChevronLeft size={16}/></Button>
      <div className="w-16 shrink-0"><Input className="text-center tabular-nums" aria-label="预览页码" inputMode="numeric" maxLength={6} value={pageInput} disabled={!frame} onChange={event=>setPageInput(event.target.value)}/></div>
      <span className="whitespace-nowrap text-sm tabular-nums">/ {frame?.pages??0}</span>
      <Button className="whitespace-nowrap" type="submit" size="sm" variant="secondary" disabled={!frame}>跳转</Button>
      <Button type="button" size="icon" variant="secondary" aria-label="下一页" disabled={!frame||frame.page>=frame.pages} onClick={()=>setPage(frame!.page+1)}><ChevronRight size={16}/></Button>
    </form>
  </section>;
}

function Workbench({state,task,go}:{state:State;task?:Task;go:(page:string)=>void}) {
  const [uploadEpoch,setUploadEpoch]=useState(0);
  const [uploaded,setUploaded]=useState<Record<string,string>>({});
  useEffect(()=>{
    if(state.files.length===0&&!state.importBusy&&Object.keys(uploaded).length>0){setUploaded({});setUploadEpoch(x=>x+1);}
  },[state.files.length,state.importBusy,uploaded]);
  return <div className="grid items-start gap-4 min-[900px]:grid-cols-[minmax(16rem,2fr)_minmax(0,3fr)]">
    <div className="grid min-w-0 gap-4">
      <section className={`${sectionClass} grid gap-3`} aria-label="文件导入">
        <div className="flex items-center justify-between gap-2"><h2 className="font-semibold">文件导入</h2><Badge>{state.files.length} 份</Badge></div>
        <div data-component="AnimatedFileUpload" className="max-h-[48vh] overflow-auto"><AnimatedFileUpload key={uploadEpoch} accept=".pdf" multiple maxFiles={500} maxSize={0} disabled={state.importBusy} variant="compact" dropTitle="拖入论文 PDF" dropSubtitle="点击选择文件，支持多份" uploadHandler={async(item)=>{
          if(!item.rawFile)throw new Error('文件不可用');
          const result=await upload(item.rawFile);
          setUploaded(current=>({...current,[item.id]:result.id}));
        }} onRemove={id=>{if(uploaded[id])invoke('removeFile',{id:uploaded[id]});}} renderFileDetail={item=>{
          const file=state.files.find(x=>x.id===uploaded[item.id]);
          return file?<Button size="sm" variant="ghost" onClick={()=>invoke('selectFile',{id:file.id})} aria-label={`预览 ${file.filename}`}>{file.pages} 页</Button>:null;
        }}/></div>
        <div className="flex flex-wrap gap-2"><Button variant="secondary" size="sm" leftIcon={<Plus size={14}/>} disabled={state.importBusy} onClick={()=>invoke('browsePdf')}>选择文件</Button><Button variant="ghost" size="sm" disabled={state.importBusy||!state.files.length} onClick={()=>{invoke('command',{name:'clearFiles'});setUploaded({});setUploadEpoch(x=>x+1);}}>清空</Button></div>
        {state.files.length>0&&<ul className="grid max-h-44 gap-1 overflow-auto">{state.files.filter(file=>!Object.values(uploaded).includes(file.id)).map(file=><li key={file.id} className="flex items-center gap-2"><Button className="min-w-0 flex-1 justify-start" variant={file.id===state.selectedFile?'secondary':'ghost'} leftIcon={<FileText size={15}/>} onClick={()=>invoke('selectFile',{id:file.id})}><span className="truncate" title={file.filename}>{file.filename}</span></Button><span className="shrink-0 text-xs text-text-secondary">{file.pages} 页</span><Button variant="ghost" size="icon" aria-label={`移除 ${file.filename}`} disabled={state.importBusy} onClick={()=>invoke('removeFile',{id:file.id})}><Trash2 size={14}/></Button></li>)}</ul>}
      </section>
      <section className={`${sectionClass} grid gap-4`}>
        <h2 className="font-semibold">语言与输出</h2>
        <div className="grid grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] items-end gap-2"><Pick name="source" label="源语言" value={state.source} options={state.languages}/><ArrowRight size={15} className="mb-3"/><Pick name="target" label="目标语言" value={state.target} options={state.targets}/></div>
        <Toggle name="allPages" label="全部页面" value={state.allPages}/>
        {!state.allPages&&<TextField name="pages" label="页码范围" value={state.pages} placeholder="例如 1,3,6-8"/>}
        <div className="flex flex-wrap gap-4"><Toggle name="dual" label="双语对照" value={state.dual}/><Toggle name="mono" label="仅译文" value={state.mono}/><Toggle name="autoTerms" label="提取术语" value={state.autoTerms}/></div>
      </section>
      <section className={`${sectionClass} grid gap-3`}>
        <h2 className="font-semibold">保存位置</h2>
        <Toggle name="useSourceDirectory" value={state.useSourceDirectory} label="直接保存到源 PDF 旁边"/>
        {state.useSourceDirectory?<p className={quiet}>{state.workSaveDestination}</p>:<><TextField name="taskDirectory" label="本次目录" value={state.taskDirectory} placeholder={state.saveDirectory}/><Button size="sm" variant="secondary" onClick={()=>invoke('folder',{target:'task'})}><FolderOpen size={15}/>选择目录</Button></>}
      </section>
      <div className="grid gap-3 rounded-xl border border-border bg-surface p-3">
        <div className="flex items-center justify-between gap-2"><div className="min-w-0"><p className="truncate font-semibold">{state.activeChannelName}</p><p className="truncate text-xs text-text-secondary">{state.languageSummary}</p></div><Button variant="ghost" size="sm" onClick={()=>go('settings')}>渠道管理</Button></div>
      </div>
    </div>
    <div className="grid min-w-0 gap-4"><Preview state={state} task={task}/><section className={`${sectionClass} grid gap-3`}><div className="flex items-center justify-between"><h2 className="font-semibold">翻译进度</h2><Button variant="ghost" size="sm" onClick={()=>go('tasks')}>任务队列</Button></div>{task&&<TaskProgress task={task}/>}<p className={quiet}>{state.batchSummary}</p>{!state.assetsReady&&<Alert action={<Action name="prepareAssets">准备资源</Action>}>{state.assetsState}</Alert>}</section></div>
  </div>;
}

const taskColumns:ColumnDef<Task>[]=[
  {id:'filename',header:'文档',accessorKey:'filename',sortable:true,priority:'high',cell:({row})=><span className="block max-w-64 truncate" title={row.filename}>{row.filename}</span>},
  {id:'languages',header:'语言',accessorKey:'languages',sortable:true},
  {id:'status',header:'状态',accessorKey:'statusLabel',sortable:true,filterable:true,cell:({row})=><Status task={row}/>},
  {id:'progress',header:'进度',accessorKey:'progress',sortable:true,cell:({row})=><span title={row.stage}>{Math.round(row.progress)}%</span>},
];

function Tasks({state,go}:{state:State;go:(page:string)=>void}) {
  const showTask=(id:string,page:string)=>void call('selectTask',{id}).then(()=>go(page)).catch(report);
  return <div className="grid gap-4">
    <div data-component="AdvancedDataTable"><AdvancedDataTable title="翻译任务" searchPlaceholder="搜索文档、语言或状态" data={state.tasks} columns={taskColumns} renderSubComponent={task=><div className="grid gap-4 p-2" data-task-id={task.id}>
      <TaskProgress task={task}/>
      <div className="flex flex-wrap gap-2">
        <Button variant="secondary" onClick={()=>showTask(task.id,'workbench')}>预览文档</Button>
        {task.status==='done'&&<Button variant="secondary" onClick={()=>showTask(task.id,'results')}>保存结果</Button>}
        {!task.terminal&&<Button variant="secondary" onClick={()=>invoke('taskAction',{id:task.id,name:'cancel'})}>取消任务</Button>}
        {['failed','cancelled'].includes(task.status)&&<Button variant="secondary" onClick={()=>invoke('taskAction',{id:task.id,name:'retry'})}>按原配置重试</Button>}
        {task.savedFiles.length>0&&<><Button variant="secondary" onClick={()=>invoke('openFile',{task:task.id,index:0,folder:false})}>打开已保存文件</Button><Button variant="secondary" onClick={()=>invoke('openFile',{task:task.id,index:0,folder:true})}>所在目录</Button></>}
      </div>
    </div>}/></div>
    <div className="flex flex-wrap gap-2"><Action name="moreHistory" disabled={!state.moreHistory}>更多历史</Action><Button variant="ghost" onClick={()=>{if(window.confirm('清除终态历史？已保存文件将保留。'))void command('clearHistory').catch(report);}}>清除终态历史</Button></div>
  </div>;
}

function Results({state,task}:{state:State;task?:Task}) {
  const history=state.tasks.filter(item=>item.terminal);
  const groups=new Map<string,Task[]>();
  for(const item of history) {
    const group=groups.get(item.articleKey);
    if(group) group.push(item);
    else groups.set(item.articleKey,[item]);
  }
  const items:DataRowItem[]=Array.from(groups,([id,tasks])=>({id,user:{name:tasks[0].articleTitle,email:tasks[0].channelName},status:tasks[0].status==='done'?'active':tasks[0].status==='failed'?'churned':'paused',revenue:`${tasks.length} 次`,date:tasks[0].createdLabel}));
  return <div className="grid min-w-0 gap-4">
    <section className="grid gap-3" aria-label="文章记录"><h2 className="font-semibold">文章记录</h2>{items.length>0?<div data-component="ExpandableDataRow"><ExpandableDataRow items={items} defaultExpandedIds={[]} renderDetails={item=><div className="grid gap-2">{groups.get(item.id)?.map(record=><div className="flex flex-wrap items-center justify-between gap-2" key={record.id}><div><div className="text-sm font-medium">{record.createdLabel} · {record.languages}</div><div className={quiet}>{record.channelName}</div></div><Status task={record}/><Button variant="secondary" size="sm" onClick={()=>invoke('selectTask',{id:record.id})}>查看版本</Button></div>)}</div>}/></div>:<Alert>完成的翻译会按文章显示在这里。</Alert>}<div><Action name="moreHistory" disabled={!state.moreHistory}>更多历史</Action></div></section>
    {task?.terminal&&<section className={`${sectionClass} grid gap-4`} aria-label="当前结果"><div className="flex items-center justify-between gap-2"><h2 className="min-w-0 truncate font-semibold" title={task.filename}>{task.filename}</h2><Status task={task}/></div>
      {task.status==='done'&&<><div className="flex flex-wrap gap-4"><Toggle name="exportDual" label="双语对照" value={state.exportDual} disabled={!state.hasDualOutput}/><Toggle name="exportMono" label="仅译文" value={state.exportMono} disabled={!state.hasMonoOutput}/>{state.hasGlossaryOutput&&<Toggle name="exportGlossary" label="术语表" value={state.exportGlossary}/>}</div><Toggle name="exportToSource" label="直接保存到源 PDF 旁边" value={state.exportToSource} disabled={!state.hasSourceDirectory}/>{!state.exportToSource&&<TextField name="exportDirectory" label="保存目录" value={state.exportDirectory}/>}<p className={`${quiet} break-all`}>{state.exportDestination}</p><div className="flex flex-wrap gap-2"><Button variant="secondary" onClick={()=>invoke('folder',{target:'export'})}>更改目录</Button><Action name="defaultExport">使用默认目录</Action><AsyncAction name="export" label="保存选中结果" busy="正在保存…" success="已保存" disabled={!state.canExport}/></div></>}
      {task.error&&<Alert tone="danger">{task.error}</Alert>}
      {task.savedFiles.map((file,index)=><div key={file.fullPath} className="grid gap-2 rounded-lg bg-surface-raised p-3"><strong className="break-all text-sm">{file.filename}</strong><p className={`${quiet} break-all`}>{file.fullPath}</p><div className="flex flex-wrap gap-2"><Button variant="secondary" size="sm" onClick={()=>invoke('openFile',{task:task.id,index,folder:false})}>打开文件</Button><Button variant="secondary" size="sm" onClick={()=>invoke('openFile',{task:task.id,index,folder:true})}>所在目录</Button></div></div>)}
    </section>}
  </div>;
}

function Settings({state}:{state:State}) {
  return <div className="grid gap-4"><section className={`${sectionClass} grid gap-5 lg:grid-cols-[12rem_minmax(0,1fr)]`}>
    <aside className="grid content-start gap-2"><div className="flex justify-between gap-2"><h2 className="font-semibold">渠道</h2><Action name="newChannel" variant="ghost">新建</Action></div>{state.channels.map(channel=><Button key={channel.id} variant={channel.id===state.selectedChannel?'secondary':'ghost'} className="justify-start" title={channel.summary} onClick={()=>invoke('selectChannel',{id:channel.id})}><span className="truncate">{channel.name}</span></Button>)}<Action name="activateChannel" disabled={!state.selectedChannel}>使用所选渠道</Action><Button variant="ghost" disabled={!state.selectedChannel} onClick={()=>{if(window.confirm('删除所选渠道？'))void command('deleteChannel').catch(report);}}>删除所选渠道</Button></aside>
    <div className="grid min-w-0 gap-3" key={state.selectedChannel??'draft'}><div className="flex items-center justify-between gap-3"><h2 className="font-semibold">编辑渠道</h2><Badge>{state.activeChannelName}</Badge></div>
      <div className="grid gap-3 sm:grid-cols-2"><TextField name="channelName" label="渠道名称" value={state.channelName}/><Pick name="service" label="翻译引擎" value={state.service} options={state.services.map(code=>({code,label:code}))}/></div>
      <TextField name="baseUrl" label="API 地址" value={state.baseUrl} placeholder="OpenAI 兼容地址"/>
      <Password key={state.keyReset}/>
      <p className={quiet}>{state.apiKeyState}</p><Toggle name="clearChannelKey" label="清除此渠道已存密钥" value={state.clearChannelKey}/>
      <div data-component="ModelPicker"><ModelPicker label="已探测的模型" variant="field" searchable value={state.model} placeholder="探测后选择模型" models={state.detectedModels.map(id=>({id,name:id,provider:state.service}))} onChange={id=>void field('model',id).catch(report)}/></div>
      <TextField name="model" label="手动输入模型 ID" value={state.model}/>
      <div className="flex flex-wrap gap-2"><AsyncAction name="discoverModels" label="探测模型" busy="探测中…" success="已获取模型" disabled={!state.ready}/><AsyncAction name="testChannel" label="测试渠道" busy="测试中…" success="连接成功" disabled={!state.ready}/><AsyncAction name="saveChannel" label="保存并使用" busy="正在保存…" success="已保存" disabled={!state.ready}/></div>
      <Alert>{state.channelState}</Alert>
    </div>
  </section>
  <section className={`${sectionClass} grid gap-4`}><h2 className="font-semibold">保存与数据</h2><TextField name="saveDirectory" label="默认保存目录" value={state.saveDirectory}/><Toggle name="useSourceDirectory" label="默认保存到源 PDF 旁边" value={state.useSourceDirectory}/><div className="flex flex-wrap gap-2"><Button variant="secondary" onClick={()=>invoke('folder',{target:'default'})}>选择目录</Button><Action name="saveDirectory">保存目录与方式</Action><Action name="resume">重试待同步操作</Action><Action name="dismissPending" variant="ghost">清除待同步记录</Action></div><p className={`${quiet} break-all`}>{state.dataDirectory}</p></section>
  <section className={`${sectionClass} grid gap-4`}><h2 className="font-semibold">资源与性能</h2><div className="grid gap-3 sm:grid-cols-2"><Pick name="tier" label="运行档位" value={state.tier} options={state.tiers}/><TextField name="qps" label="每秒请求数（QPS）" value={state.qps}/></div><p className={quiet}>{state.effectivePolicy}</p><Alert>{state.assetsState}</Alert><progress className="h-1.5 w-full" value={state.assetsProgress} max={100} aria-label="翻译资源进度"/><div className="flex flex-wrap gap-2"><Action name="prepareAssets">准备 / 重试资源</Action><Action name="cancelAssets">取消准备</Action><Action name="restart">重试启动服务</Action></div></section>
  <section className={`${sectionClass} grid gap-4`}><h2 className="font-semibold">外观与更新</h2><Pick name="theme" label="应用主题" value={state.theme} options={state.themes}/><Toggle name="reduceMotion" label="减少动效" value={state.reduceMotion}/><Toggle name="autoCheckUpdates" label="启动时检查更新" value={state.autoCheckUpdates}/><p className={quiet}>{state.updateState}</p><div className="flex flex-wrap gap-2"><Action name="checkUpdate">检查更新</Action><Action name="downloadUpdate" disabled={!state.canDownloadUpdate}>下载更新</Action><Action name="installUpdate" disabled={!state.canInstallUpdate}>安装已校验的更新</Action></div></section>
  <div><AsyncAction name="saveSettings" label="保存设置" busy="正在保存…" success="已保存" disabled={!state.ready}/></div>
  </div>;
}

function Password() {
  return <label className="grid gap-1.5 text-sm font-medium">API 密钥<Input type="password" aria-label="API 密钥" placeholder="留空保留已保存密钥" autoComplete="off" onChange={event=>invoke('field',{field:'apiKey',value:event.target.value})}/></label>;
}

const glossaryColumns:ColumnDef<State['glossaryRows'][number]>[]=[{id:'source',header:'原文术语',accessorKey:'source',sortable:true},{id:'target',header:'译文术语',accessorKey:'target',sortable:true},{id:'file',header:'来源文件',accessorKey:'file',sortable:true}];
function Glossary({state}:{state:State}) {
  return <div className="grid gap-4"><div className="flex gap-2"><Button variant="primary" onClick={()=>invoke('browseGlossary')}>导入术语表</Button><Button variant="secondary" onClick={()=>invoke('loadGlossary')}>刷新</Button></div><AdvancedDataTable title="术语表" searchPlaceholder="搜索术语" data={state.glossaryRows} columns={glossaryColumns}/></div>;
}

function App() {
  const [state,setState]=useState<State>();
  const [page,setPage]=useState('workbench');
  const [error,setError]=useState('');
  useEffect(()=>{connect(setState);const listener=(event:Event)=>setError((event as CustomEvent<string>).detail);window.addEventListener('desktop-error',listener);return()=>window.removeEventListener('desktop-error',listener);},[]);
  useEffect(()=>{document.documentElement.classList.toggle('dark',Boolean(state?.dark));},[state?.dark]);
  useEffect(()=>{
    const select=(event:KeyboardEvent)=>{if(event.ctrlKey&&event.key.toLowerCase()==='o'&&page==='workbench'){event.preventDefault();invoke('browsePdf');}};
    window.addEventListener('keydown',select);return()=>window.removeEventListener('keydown',select);
  },[page]);
  const go=(next:string)=>{
    if(page==='settings'&&next!==page)invoke('discardCredential');
    setPage(next);setError('');
    if(next==='glossary')invoke('loadGlossary');
  };
  const task=state?.tasks.find(x=>x.id===state.selectedTask);
  const firstResult=state?.tasks.find(x=>x.terminal)?.id;
  useEffect(()=>{
    if(page==='results'&&!task?.terminal&&firstResult)invoke('selectTask',{id:firstResult});
  },[page,task?.terminal,firstResult]);
  if(!state)return <main className="grid h-dvh place-items-center bg-background text-text-primary"><Alert>正在连接本机翻译工作区…</Alert></main>;
  return <MotionConfig reducedMotion={state.reduceMotion?'always':'user'}><div className="flex h-dvh overflow-hidden bg-background font-sans text-text-primary">
    <Sidebar sections={navigation} activeId={page} onActiveChange={go} header={<div className="flex items-center gap-2 p-2"><FileText size={20}/><span className="truncate text-sm font-semibold">PDFMathTranslate</span></div>} footer={<p className="truncate px-2 text-xs text-text-secondary" title={state.summary}>{state.summary}</p>}/>
    <main className="min-w-0 flex-1 overflow-y-auto" key={page}>
      <header className="sticky top-0 z-20 flex flex-wrap items-center justify-between gap-3 border-b border-border bg-background px-5 py-4"><div><h1 className="text-xl font-semibold tracking-tight">{navigation[0].items.find(x=>x.id===page)?.label}</h1><p className="text-xs text-text-secondary">{state.serviceState} · {state.syncState}</p></div><div className="flex items-center gap-2">{page==='workbench'&&<div data-component="MorphingButton"><AsyncAction name="submit" label={state.submitLabel} busy="正在加入队列…" success="已加入队列" disabled={!state.canSubmit}/></div>}<Button variant="secondary" size="icon" aria-label={state.dark?'切换浅色':'切换深色'} onClick={()=>void command('toggleTheme').catch(report)}>{state.dark?<Sun size={16}/>:<Moon size={16}/>}</Button></div></header>
      <div className="mx-auto grid max-w-screen-2xl gap-4 px-5 py-4">
        {error&&<Alert tone="danger" key={error} dismissible onDismiss={()=>setError('')}>{error}</Alert>}
        <div data-component="Alert"><Alert>{state.notice}</Alert></div>
        {page==='workbench'&&<Workbench state={state} task={task} go={go}/>}{page==='tasks'&&<Tasks state={state} go={go}/>}{page==='results'&&<Results state={state} task={task}/>}{page==='settings'&&<Settings state={state}/>}{page==='glossary'&&<Glossary state={state}/>}
      </div>
    </main>
  </div></MotionConfig>;
}

createRoot(document.getElementById('root')!).render(<App/>);
