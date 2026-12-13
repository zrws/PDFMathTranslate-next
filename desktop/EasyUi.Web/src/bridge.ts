export type Choice = {code: string; label: string};
export type SavedFile = {filename: string; fullPath: string; format: string};
export type Task = {id:string; filename:string; status:string; phase:string; statusLabel:string; stage:string; error:string; progress:number; terminal:boolean; articleKey:string; articleTitle:string; createdLabel:string; channelName:string; languages:string; kinds:string[]; savedFiles:SavedFile[]; stagedFiles?:{kind:string; filename:string; fullPath:string}[]; requestedDirectory?:string; saveError?:string; saving?:boolean; glossaryReused?:boolean; glossaryScope?:string};
export type Channel = {id:string; name:string; summary:string; service:string; model:string; apiKeySet:boolean};
export type State = {
  host?:'rust'; channelDirty?:boolean;
  ready:boolean; assetsReady:boolean; serviceState:string; syncState:string; notice:string; assetsState:string; assetsProgress:number; effectivePolicy:string; versionDescription:string;
  canSubmit:boolean; importBusy:boolean; submitLabel:string; batchSummary:string; languageSummary:string; workSaveDestination:string;
  pages:string; allPages:boolean; dual:boolean; mono:boolean; autoTerms:boolean; hasRustLayout?:boolean; rustLayout?:boolean; saveDirectory:string; taskDirectory:string; defaultDirectory?:string; defaultToSource?:boolean; savedToSource?:boolean; useSourceDirectory:boolean;
  source:string|null; target:string|null; languages:Choice[]; targets:Choice[]; channels:Channel[]; selectedChannel:string|null; activeChannelName:string; activeModel:string;
  activeChannelId:string; channelGuides:Record<string,{endpoint:boolean;key:boolean;model:boolean;probe:boolean;defaultUrl:string}>;
  channelName:string; channelState:string; service:string; services:string[]; baseUrl:string; model:string; detectedModels:string[]; apiKeyState:string; clearChannelKey:boolean; keyReset:number;
  qps:string; tiers:Choice[]; tier:string; autoCheckUpdates:boolean; updateState:string; canDownloadUpdate:boolean; canInstallUpdate:boolean;
  dark:boolean; reduceMotion:boolean; theme:string; themes:Choice[]; selectedFile:string|null; files:{id:string; filename:string; pages:number; bytes:number}[];
  tasks:Task[]; selectedTask:string|null; summary:string; moreHistory:boolean; exportDirectory:string; exportDestination:string; exportToSource:boolean;
  exportDual:boolean; exportMono:boolean; exportGlossary:boolean; hasSourceDirectory:boolean; hasDualOutput:boolean; hasMonoOutput:boolean; hasGlossaryOutput:boolean;
  canExport:boolean; canCancel:boolean; canRetry:boolean; dataDirectory:string; glossaryRows:{source:string; target:string; file:string}[];
};

type Request = {id:number; action:string; data?:object};
type Message = {type:'state';data:State}|{type:'reply';id:number;ok:boolean;data:unknown}|{type:'windowState';maximized:boolean};
type Host = {
  postMessage(message:Request|{action:'ready'}):void;
  postMessageWithAdditionalObjects(message:Request,objects:File[]):void;
  addEventListener(type:'message',callback:(event:MessageEvent<Message>)=>void):void;
};
const host = (window as unknown as {chrome?:{webview?:Host}}).chrome?.webview;
const pending = new Map<number, {resolve:(value:unknown)=>void;reject:(error:Error)=>void;timer:number}>();
let sequence = 0;

export function connect(onState:(state:State)=>void) {
  host?.addEventListener('message', ({data}) => {
    if(data.type === 'state') {onState(data.data);return;}
    if(data.type === 'windowState') {window.dispatchEvent(new CustomEvent('host-maximized',{detail:data.maximized}));return;}
    const request = pending.get(data.id);
    if(!request) return;
    clearTimeout(request.timer);
    pending.delete(data.id);
    if(data.ok) request.resolve(data.data);
    else request.reject(new Error(String(data.data)));
  });
  host?.postMessage({action:'ready'});
}

export function call<T=unknown>(action:string,data?:object,file?:File): Promise<T> {
  return new Promise<T>((resolve,reject)=>{
    if(!host){reject(new Error('请从 PDFMathTranslate 桌面窗口启动。'));return;}
    const id=++sequence;
    const timer=window.setTimeout(()=>{pending.delete(id);reject(new Error('等待桌面操作超时。'));},300000);
    pending.set(id,{resolve:value=>resolve(value as T),reject,timer});
    try {
      const request={id,action,data};
      if(file) host.postMessageWithAdditionalObjects(request,[file]);
      else host.postMessage(request);
    } catch(error) {
      clearTimeout(timer);pending.delete(id);reject(error);
    }
  });
}

let uploadQueue = Promise.resolve();
export function upload(file:File) {
  const result=uploadQueue.then(()=>call<{id:string}>('import',{},file));
  uploadQueue=result.then(()=>{},()=>{});
  return result;
}
