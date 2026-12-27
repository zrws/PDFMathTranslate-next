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
type DocGroup = {id:string; filename:string; started:number; channel:string; count:number; failures:number; tasks:number};
type Page = {rows:Entry[]; next:number|null; groups?:DocGroup[]};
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
  const [group,setGroup]=useState<DocGroup|null>(null);
  const [before,setBefore]=useState(0);
  const [refresh,setRefresh]=useState(0);
  const [loading,setLoading]=useState(true);
  const [error,setError]=useState('');
  const needsFinalRefresh=useRef(false);
  useEffect(()=>{
    // Arm the next poll only after the previous one settled. If the job ends
    // mid-request, read the final events once after that response arrives.
    if(before){needsFinalRefresh.current=false;return;}
    if(running)needsFinalRefresh.current=true;
    if(loading)return;
    if(!running){
      if(needsFinalRefresh.current){
        needsFinalRefresh.current=false;
        setRefresh(x=>x+1);
      }
      return;
    }
    const refreshLatest=()=>{if(!document.hidden)setRefresh(x=>x+1);};
    const timer=window.setTimeout(refreshLatest,5000);
    document.addEventListener('visibilitychange',refreshLatest);
    return ()=>{window.clearTimeout(timer);document.removeEventListener('visibilitychange',refreshLatest);};
  },[before,running,loading]);
  useEffect(()=>{
    let active=true;
    setLoading(true);setError('');
    call<Page>('modelCalls',{taskId,failures,before,grouped:!taskId,document:group?.id??''}).then(result=>{
      if(active)setPage(old=>before?{...result,rows:[...old.rows,...result.rows]}:result);
    }).catch(err=>{if(active)setError(err instanceof Error?err.message:'读取调用记录失败');})
      .finally(()=>{if(active)setLoading(false);});
    return ()=>{active=false;};
  },[taskId,failures,before,refresh,group?.id]);
  function reload(){setBefore(0);setRefresh(x=>x+1);}
  function openGroup(next:DocGroup|null){setPage({rows:[],next:null});setBefore(0);setGroup(next);}
  const heading=taskId?filename:group?.filename??'按文件查看';
  const groupColumns:ColumnDef<DocGroup>[]=[
    {id:'filename',header:'文档',accessorKey:'filename',priority:'high',cell:({row})=><div className="grid min-w-0 max-w-72 gap-1"><span className="truncate" title={row.filename}>{row.filename}</span><span className="truncate text-xs text-text-secondary">{row.tasks>0?row.tasks+' 次任务 · '+row.id.slice(0,8):'非文档请求'}</span></div>},
    {id:'started',header:'最近调用',accessorKey:'started',sortable:true,cell:({row})=><time className="whitespace-nowrap tabular-nums">{timeFormat.format(row.started*1000)}</time>},
    {id:'channel',header:'最近渠道',accessorKey:'channel',cell:({row})=><span className="block max-w-36 truncate" title={row.channel}>{row.channel}</span>},
    {id:'count',header:'调用',accessorKey:'count',sortable:true},
    {id:'failures',header:'失败',accessorKey:'failures',sortable:true,cell:({row})=>row.failures?<Badge tone="danger">{row.failures}</Badge>:0},
    {id:'detail',header:'操作',priority:'high',cell:({row})=><Button size="sm" variant="secondary" onClick={()=>openGroup(row)}>查看调用</Button>},
  ];
  const data=page.rows.map(row=>({...row,action:kinds[row.kind],outcome:statuses[row.status]}));
  return <section className="grid min-w-0 grid-cols-1 gap-4">
    <div className="flex flex-wrap items-center justify-between gap-3">
      <div className="min-w-0"><h2 className="truncate text-base font-semibold" title={heading}>{heading}</h2><p className="mt-1 text-sm text-text-secondary">本机保留最近 2,000 条。{page.groups?'同一文件的翻译与术语提取合并统计。':'展开一行可查看用量或失败原因。'}{page.next!=null&&'搜索仅覆盖已载入的记录。'}</p></div>
      <div className="flex flex-wrap items-center gap-3">{group&&<Button size="sm" variant="ghost" onClick={()=>openGroup(null)}>返回文件列表</Button>}{taskId&&<Button size="sm" variant="ghost" onClick={onClear}>查看全部记录</Button>}
        <StretchSwitch label="只看失败" checked={failures} onChange={v=>{setPage({rows:[],next:null});setBefore(0);setFailures(v);}}/>
        <Button size="sm" variant="secondary" leftIcon={<RefreshCw size={14}/>} disabled={loading} onClick={reload}>刷新记录</Button></div>
    </div>
    {error&&<Alert tone="danger">{error}</Alert>}
    {!error && page.groups?.length?<AdvancedDataTable key="documents" title="文件汇总" searchPlaceholder="搜索文件名或最近渠道" data={page.groups} columns={groupColumns} getRowId={row=>row.id}/>:!error && (loading || data.length>0)?<AdvancedDataTable key="entries" title="请求明细" searchPlaceholder="搜索文档、模型或渠道" data={data} columns={columns} getRowId={row=>String(row.id)} isLoading={loading && !data.length}
      renderSubComponent={row=><div className="grid min-w-0 grid-cols-1 gap-2 break-all p-2 text-sm">
        <p>{row.action} · {row.model || row.channel}{row.filename && ' · '+row.filename}</p>
        {row.status==='error'&&<Alert tone="danger">{diagnostic(row.code)}</Alert>}
        {row.kind!=='discovery'&&<p>输入 Token {row.input_tokens??'未返回'}　输出 Token {row.output_tokens??'未返回'}</p>}
        {(row.kind==='translation'||row.kind==='terminology')&&<p className="text-xs text-text-secondary">每条对应一次翻译引擎调用。SDK 内部重试合并计时，命中本机缓存会跳过调用。</p>}
      </div>}/>:!error&&<p className="border-y border-border py-8 text-sm text-text-secondary">{failures?'当前范围暂无失败记录。':taskId?'这份文档还没有调用记录。旧任务和本机缓存命中不会补录。':'尚无调用记录。探测模型、测试渠道或翻译文档后，可在这里查看。'}</p>}
    {page.next!=null&&!error&&<div><Button variant="secondary" size="sm" disabled={loading} onClick={()=>setBefore(page.next!)}>载入更早记录</Button></div>}
  </section>;
}
