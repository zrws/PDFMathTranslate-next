export type Choice = {code: string; label: string};
export type SavedFile = {filename: string; fullPath: string; format: string};
export type Task = {
  parentTaskId?:string|null; unsavedKinds?:string[];
  legacyWeb?:boolean; hasSource?:boolean;
  peakRssBytes?:number|null; totalSeconds?:number|null; layoutCacheHits?:number|null;
  skippedScans?:number|null; extractionComplete?:boolean|null; mainTokens?:number|null; termTokens?:number|null;
  id:string; filename:string; status:string; phase:string; statusLabel:string; stage:string; error:string; progress:number|null; cancelling?:boolean; terminal:boolean; articleKey:string; articleTitle:string; createdLabel:string; channelName:string; languages:string; kinds:string[]; savedFiles:SavedFile[]; stagedFiles?:{kind:string; filename:string; fullPath:string}[]; requestedDirectory?:string; saveError?:string; saving?:boolean; unplacedLines?:number; glossaryReused?:boolean; glossaryScope?:string};
export type Channel = {id:string; name:string; summary:string; service:string; model:string; apiKeySet:boolean};
export type ProviderValue = string | number | boolean | null;
export type ChannelGuide = {
  endpoint:boolean; key:boolean; model:boolean; probe:boolean; defaultUrl:string; defaultModel?:string;
  defaults?:Record<string,ProviderValue>; types?:Record<string,'int'|'str'|'bool'>;
};
export type State = {
  host?:'rust'; channelDirty?:boolean; optionsDirty?:boolean;
  ready:boolean; assetsReady:boolean; serviceState:string; syncState:string; notice:string; assetsState:string; assetsProgress:number; effectivePolicy:string; versionDescription:string;
  importDone?:number; importTotal?:number; importErrors?:string[];
  canSubmit:boolean; importBusy:boolean; submitLabel:string; batchSummary:string; languageSummary:string; workSaveDestination:string;
  pages:string; allPages:boolean; dual:boolean; mono:boolean; autoTerms:boolean; watermarkMode?:string; translationFirst?:boolean; alternatePages?:boolean; selectedPagesOnly?:boolean;
  ignoreCache?:boolean; ocrReady?:boolean; imageOcr?:boolean; plainText?:boolean; splitShortLines?:boolean; translateTables?:boolean;
  primaryFont?:string; customPrompt?:string; poolSize?:string;
  hasDualClean?:boolean; exportDualClean?:boolean; hasMonoClean?:boolean; exportMonoClean?:boolean; saveDirectory:string; taskDirectory:string; defaultDirectory?:string; defaultToSource?:boolean; savedToSource?:boolean; useSourceDirectory:boolean;
  source:string|null; target:string|null; languages:Choice[]; targets:Choice[]; channels:Channel[]; selectedChannel:string|null; activeChannelName:string; activeModel:string;
  activeChannelId:string; channelGuides:Record<string,ChannelGuide>;
  layoutMode?:'local'|'remote'|'invalid';
  canExtractTerms?:boolean; enhanceCompatibility?:boolean;
  channelName:string; channelState:string; channelProbeResult?:boolean; service:string; services:string[]; baseUrl:string; model:string; detectedModels:string[]; apiKeyState:string; clearChannelKey:boolean; keyReset:number;
  qps:string; tiers:Choice[]; tier:string; supportsUpdates?:boolean; autoCheckUpdates:boolean; updateState:string; canDownloadUpdate:boolean; canInstallUpdate:boolean;
  dark:boolean; reduceMotion:boolean; theme:string; themes:Choice[]; selectedFile:string|null; files:{id:string; filename:string; pages:number; bytes:number; legacyWeb?:boolean}[];
  tasks:Task[]; selectedTask:string|null; summary:string; moreHistory:boolean; exportDirectory:string; exportDestination:string; exportToSource:boolean;
  exportDual:boolean; exportMono:boolean; exportGlossary:boolean; hasSourceDirectory:boolean; hasDualOutput:boolean; hasMonoOutput:boolean; hasGlossaryOutput:boolean;
  canExport:boolean; canCancel:boolean; canRetry:boolean; dataDirectory:string; glossaryRows:{source:string; target:string; file:string; rowKey?:string}[];
  glossaryOffset?:number; glossaryTotal?:number; glossaryPageSize?:number; glossaryQuery?:string;
};

type Request = {id:number; action:string; data?:object};
type Message = {type:'state';data:State}|{type:'patch';data:Partial<State>;changedTasks?:[number,Task][]}|{type:'reply';id:number;ok:boolean;data:unknown}|{type:'windowState';maximized:boolean;minimized?:boolean};
type Host = {
  postMessage(message:Request|{action:'ready'}):void;
  postMessageWithAdditionalObjects(message:Request,objects:File[]):void;
  addEventListener(type:'message',callback:(event:MessageEvent<Message>)=>void):void;
};
const host = (window as unknown as {chrome?:{webview?:Host}}).chrome?.webview;
const pending = new Map<number, {resolve:(value:unknown)=>void;reject:(error:Error)=>void;timer:number}>();
let sequence = 0;

export function connect(onState:(state:State)=>void) {
  let current:State|undefined;
  host?.addEventListener('message', ({data}) => {
    if(data.type === 'state') {current=data.data;onState(current);return;}
    if(data.type === 'patch') {
      // WebView2 delivers messages in order. Reconnect if a renderer reload
      // lost the initial snapshot or a task no longer matches its index.
      if(!current||data.changedTasks?.some(([i,t])=>current?.tasks[i]?.id!==t.id)){
        host?.postMessage({action:'ready'});
        return;
      }
      current={...current,...data.data};
      if(data.changedTasks?.length){
        current.tasks=current.tasks.slice();
        for(const [index,task] of data.changedTasks)current.tasks[index]=task;
      }
      onState(current);
      return;
    }
    if(data.type === 'windowState') {
      window.dispatchEvent(new CustomEvent('host-maximized',{detail:data.maximized}));
      if(typeof data.minimized==='boolean')window.dispatchEvent(new CustomEvent('host-minimized',{detail:data.minimized}));
      return;
    }
    const request = pending.get(data.id);
    if(!request) return;
    clearTimeout(request.timer);
    pending.delete(data.id);
    if(data.ok) request.resolve(data.data);
    else request.reject(new Error(String(data.data)));
  });
  host?.postMessage({action:'ready'});
}

export function call<T=unknown>(action:string,data?:object,file?:File|File[],previewSignal?:AbortSignal): Promise<T> {
  return new Promise<T>((resolve,reject)=>{
    if(!host){reject(new Error('请从 PDFMathTranslate 桌面窗口启动。'));return;}
    if(previewSignal?.aborted){reject(new DOMException('Preview cancelled','AbortError'));return;}
    const id=++sequence;
    const detach=()=>previewSignal?.removeEventListener('abort',cancel);
    // Reuse the original request ID. An old effect's cleanup cannot abort
    // another file, even if its successor is already rendering.
    const cancel=()=>{
      if(!pending.delete(id))return;
      clearTimeout(timer);
      detach();
      try {host.postMessage({id,action:'cancelPreview'});} catch { /* Window closed. */ }
      reject(new DOMException('Preview cancelled','AbortError'));
    };
    const timer=window.setTimeout(()=>{
      if(previewSignal){cancel();return;}
      pending.delete(id);reject(new Error('等待桌面操作超时。'));
    },300000);
    pending.set(id,{resolve:value=>{detach();resolve(value as T);},reject:error=>{detach();reject(error);},timer});
    previewSignal?.addEventListener('abort',cancel,{once:true});
    try {
      const request={id,action,data};
      if(JSON.stringify(request).length>50000)throw new Error('桌面请求过长，请缩短输入内容后重试。');
      if(file) host.postMessageWithAdditionalObjects(request,Array.isArray(file)?file:[file]);
      else host.postMessage(request);
    } catch(error) {
      clearTimeout(timer);pending.delete(id);detach();reject(error);
    }
  });
}

export async function importBatch(files:File[],existing:number) {
  const remaining=Math.max(0,500-existing);
  if(files.length>remaining)throw new Error(`每批最多 500 份，还可添加 ${remaining} 份。本次选择的 ${files.length} 份均未导入，请分批选择。`);
  if(files.length)await call('import',{},files);
}

// Legacy hosts still receive a single file per request.
let uploadQueue = Promise.resolve();
export function upload(file:File) {
  const result=uploadQueue.then(()=>call<{id:string}>('import',{},file));
  uploadQueue=result.then(()=>{},()=>{});
  return result;
}
