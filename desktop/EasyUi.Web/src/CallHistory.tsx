import {useEffect, useRef, useState} from 'react';
import {RefreshCw} from 'lucide-react';
import {AdvancedDataTable, type ColumnDef} from './components/ui/AdvancedDataTable';
import {Alert} from './components/ui/alert';
import {Badge} from './components/ui/badge';
import {Button} from './components/ui/Button';
import {StretchSwitch} from './components/ui/StretchSwitch';
import {call} from './bridge';

type Entry = {
  id:number; started:number; kind:string; status:string; duration:number; channel:string; model:string;
  filename:string; task_id:string; code:string; input_tokens:number|null; output_tokens:number|null;
};
type Page = {rows:Entry[]; next:number|null};
const kinds:Record<string,string> = {translation:'文档翻译',terminology:'术语提取',test:'渠道测试',discovery:'模型探测'};
const statuses:Record<string,string> = {ok:'成功',error:'失败',cancelled:'已取消'};
const timeFormat = new Intl.DateTimeFormat('zh-CN',{month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit',second:'2-digit',hour12:false});
const problems:Record<string,string> = {
  http_400:'检查模型 ID 和请求参数',http_401:'请重新填写密钥并测试渠道',http_403:'检查模型权限或服务商访问限制',
  http_404:'核对基础地址、模型 ID 和部署名称',http_429:'检查额度，或在设置中降低每秒请求数',
  timeout:'检查服务地址与网络，稍后重试',network:'检查连接、代理与服务地址',
  invalid_response:'请核对接口协议及返回格式',engine:'检查服务配置，或打开任务查看错误',
};
function diagnostic(code:string) {
  const http=code.startsWith('http_')?'HTTP '+code.slice(5)+' · ':'';
  return http+(problems[code] || (code.startsWith('http_5')?'服务商暂时异常，稍后重试':'检查渠道配置后重试'));
}
type Display = Entry & {action:string; outcome:string};
const columns:ColumnDef<Display>[]=[
  {id:'started',header:'时间',accessorKey:'started',sortable:true,cell:({row})=><time dateTime={new Date(row.started*1000).toISOString()} className="whitespace-nowrap tabular-nums">{timeFormat.format(row.started*1000)}</time>},
  {id:'action',header:'操作',accessorKey:'action',priority:'high'},
  {id:'filename',header:'文档',accessorKey:'filename',cell:({row})=><span className="block max-w-48 truncate" title={row.filename}>{row.filename || '—'}</span>},
  {id:'channel',header:'渠道 / 模型',accessorKey:'channel',cell:({row})=><div className="grid max-w-52 gap-0.5"><span className="truncate" title={row.channel}>{row.channel}</span>{row.model&&<span className="truncate text-xs text-text-secondary" title={row.model}>{row.model}</span>}</div>},
  {id:'outcome',header:'结果',accessorKey:'outcome',cell:({row})=><Badge tone={row.status==='error'?'danger':row.status==='ok'?'success':'neutral'}>{row.outcome}</Badge>},
  {id:'duration',header:'耗时',accessorKey:'duration',sortable:true,cell:({row})=><span className="whitespace-nowrap tabular-nums">{row.duration<1000?row.duration+' ms':(row.duration/1000).toFixed(1)+' s'}</span>},
];

export function CallHistory({taskId,filename,running,onClear}:{taskId:string;filename:string;running:boolean;onClear:()=>void}) {
  const [failures,setFailures]=useState(false);
  const [page,setPage]=useState<Page>({rows:[],next:null});
  const [before,setBefore]=useState(0);
  const [refresh,setRefresh]=useState(0);
  const [loading,setLoading]=useState(true);
  const [error,setError]=useState('');
  const wasRunning=useRef(running);
  useEffect(()=>{
    const refreshLatest=()=>{if(!document.hidden)setRefresh(x=>x+1);};
    if(!before && wasRunning.current && !running)refreshLatest();
    wasRunning.current=running;
    if(before || !running)return;
    const interval=window.setInterval(refreshLatest,5000);
    document.addEventListener('visibilitychange',refreshLatest);
    return ()=>{window.clearInterval(interval);document.removeEventListener('visibilitychange',refreshLatest);};
  },[before,running]);
  useEffect(()=>{
    let active=true;
    setLoading(true);setError('');
    call<Page>('modelCalls',{taskId,failures,before}).then(result=>{
      if(active)setPage(old=>({rows:before?[...old.rows,...result.rows]:result.rows,next:result.next}));
    }).catch(err=>{if(active)setError(err instanceof Error?err.message:'读取调用记录失败');})
      .finally(()=>{if(active)setLoading(false);});
    return ()=>{active=false;};
  },[taskId,failures,before,refresh]);
  function reload(){setBefore(0);setRefresh(x=>x+1);}
  const data=page.rows.map(row=>({...row,action:kinds[row.kind],outcome:statuses[row.status]}));
  return <section className="grid min-w-0 gap-4">
    <div className="flex flex-wrap items-center justify-between gap-3">
      <div className="min-w-0"><h2 className="truncate text-base font-semibold" title={filename}>{taskId?filename:'全部渠道'}</h2><p className="mt-1 text-sm text-text-secondary">本机保留最近 2,000 条。展开一行可查看用量或失败原因。</p></div>
      <div className="flex flex-wrap items-center gap-3">{taskId&&<Button size="sm" variant="ghost" onClick={onClear}>查看全部记录</Button>}
        <StretchSwitch label="只看失败" checked={failures} onChange={v=>{setPage({rows:[],next:null});setBefore(0);setFailures(v);}}/>
        <Button size="sm" variant="secondary" leftIcon={<RefreshCw size={14}/>} disabled={loading} onClick={reload}>刷新记录</Button></div>
    </div>
    {error&&<Alert tone="danger">{error}</Alert>}
    {!error && (loading || data.length>0)?<AdvancedDataTable title="请求明细" searchPlaceholder="在已载入记录中搜索文档、模型或渠道" data={data} columns={columns} getRowId={row=>String(row.id)} isLoading={loading && !data.length}
      renderSubComponent={row=><div className="grid gap-2 p-2 text-sm">
        <p>{row.action} · {row.model || row.channel}{row.filename && ' · '+row.filename}</p>
        {row.status==='error'&&<Alert tone="danger">{diagnostic(row.code)}</Alert>}
        {row.kind!=='discovery'&&<p>输入 Token {row.input_tokens??'未返回'}　输出 Token {row.output_tokens??'未返回'}</p>}
        {(row.kind==='translation'||row.kind==='terminology')&&<p className="text-xs text-text-secondary">每条对应一次翻译引擎调用。SDK 内部重试合并计时，命中本机缓存会跳过调用。</p>}
      </div>}/>:!error&&<p className="border-y border-border py-8 text-sm text-text-secondary">{failures?'当前范围暂无失败记录。':taskId?'这份文档还没有调用记录。旧任务和本机缓存命中不会补录。':'尚无调用记录。探测模型、测试渠道或翻译文档后，可在这里查看。'}</p>}
    {page.next!=null&&!error&&<div><Button variant="secondary" size="sm" disabled={loading} onClick={()=>setBefore(page.next!)}>载入更早记录</Button></div>}
  </section>;
}
