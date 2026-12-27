import { useMotionReduced } from './lib/motion-preference';
import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type RefObject } from 'react';
import { Tooltip } from '@base-ui/react/tooltip';
import { Dialog } from '@base-ui/react/dialog';
import { ChevronLeft, ChevronRight, Expand, FileText, Maximize2, Minimize2, X } from 'lucide-react';
import { call, type State, type Task } from './bridge';
import { ActionHint } from './components/ActionHint';
import { Button } from './components/ui/Button';
import { Input } from './components/ui/Form';
import { StretchSwitch } from './components/ui/StretchSwitch';
import { Alert } from './components/ui/alert';

type Position = { page: number; pages?: number; progress?: number };
export type PreviewSelection = {
  identity: string;
  original: Position;
  translation: Position;
  output: boolean;
  fitWidth: boolean;
};
export type PreviewMemory = RefObject<PreviewSelection | null>;
type Frame = { image: string; page: number; pages: number };

function useWindowVisible() {
  const [visible, setVisible] = useState(!document.hidden);
  useEffect(() => {
    let minimized = false;
    const visibility = () => setVisible(!minimized && !document.hidden);
    const windowState = (event: Event) => {
      minimized = (event as CustomEvent<boolean>).detail;
      visibility();
    };
    document.addEventListener('visibilitychange', visibility);
    window.addEventListener('host-minimized', windowState);
    return () => {
      document.removeEventListener('visibilitychange', visibility);
      window.removeEventListener('host-minimized', windowState);
    };
  }, []);
  return visible;
}

export default function DocumentPreview({ state, task, memory, requested, onFocused }: {
  state: State;
  task?: Task;
  memory: PreviewMemory;
  requested: boolean;
  onFocused: () => void;
}) {
  const file = state.files.find(item => item.id === state.selectedFile);
  const identity = file?.id || task?.id || '';
  const title = file?.filename || task?.filename || '文档预览';
  const missingOriginal = !file && task?.legacyWeb && !task.hasSource;
  const canCompare = !file && task?.status === 'done';
  // The two PDFs can have different page counts. Keep just their cursors across
  // navigation. Focus mode shares the same request and a single decoded page.
  const positions = useRef<PreviewSelection>(memory.current?.identity === identity ? memory.current : {
    identity, original: { page: 1, pages: file?.pages }, translation: { page: 1 },
    fitWidth: false, output: false,
  });
  const [output, setOutput] = useState(positions.current.output);
  const translated = canCompare && (output || !!missingOriginal);
  const version = translated ? 'translation' : 'original';
  const valid = !!identity && (!missingOriginal || translated);
  const [page, setPage] = useState(positions.current[version].page);
  const [fitWidth, setFitWidth] = useState(positions.current.fitWidth);
  const [frame, setFrame] = useState<Frame | null>(null);
  const [failed, setFailed] = useState(false);
  const [retry, setRetry] = useState(0);
  const [pageInput, setPageInput] = useState(String(page));
  const [expanded, setExpanded] = useState(false);
  const expandButton = useRef<HTMLButtonElement>(null);
  const previousButton = useRef<HTMLButtonElement>(null);
  const nextButton = useRef<HTMLButtonElement>(null);
  const viewport = useRef<HTMLDivElement>(null);
  const visible = useWindowVisible();
  const reduced = useMotionReduced();
  const pages = frame?.pages ?? positions.current[version].pages;
  const current = frame?.page ?? page;

  useLayoutEffect(() => {
    const previous = positions.current[version];
    const progress = previous.page === current ? previous.progress : undefined;
    const last = { ...positions.current, output: translated, fitWidth, [version]: { page: current, pages, progress } };
    positions.current = last;
    if (identity) memory.current = last;
  }, [version, identity, current, pages, translated, fitWidth, memory]);
  useEffect(() => { setPageInput(String(current)); }, [version, current]);

  // Inline and focused views have different page sizes. Keep a fraction of
  // the scroll range per PDF, without retaining another image or DOM node.
  function rememberScroll() {
    const surface = viewport.current;
    if (!surface || !fitWidth || !frame) return;
    const range = surface.scrollHeight - surface.clientHeight;
    if (range > 0) positions.current[version].progress = surface.scrollTop / range;
  }
  function restoreScroll() {
    const surface = viewport.current;
    if (!surface || !frame) return;
    const progress = fitWidth ? positions.current[version].progress ?? 0 : 0;
    surface.scrollTop = progress * (surface.scrollHeight - surface.clientHeight);
  }
  // A fit change reuses the image. A new image can finish decoding later.
  useLayoutEffect(restoreScroll, [fitWidth, expanded, frame, version]);

  function toggleExpanded(open: boolean) {
    // Escape can close the portal before Chromium delivers the last scroll.
    rememberScroll();
    setExpanded(open);
  }

  useEffect(() => {
    setFrame(null);
    setFailed(false);
    // A service restart or minimize cancels in-flight work in Rust. Request
    // the visible page again only after the service and renderer are ready.
    if (!valid || !visible || !state.ready) return;
    let cancelled = false;
    const stop = state.host === 'rust' ? new AbortController() : undefined;
    void call<Frame | null>('preview', { page, output: translated, identity }, undefined, stop?.signal)
      .then(value => {
        if (cancelled) return;
        if (value) setFrame(value);
        else setFailed(true);
      })
      .catch(() => { if (!cancelled) setFailed(true); });
    return () => { cancelled = true; stop?.abort(); };
  }, [valid, visible, identity, page, translated, retry, state.host, state.ready]);

  // Scroll only in response to an explicit preview command. A background
  // progress event must never steal focus from the editor.
  useLayoutEffect(() => {
    if (!requested || !viewport.current) return;
    viewport.current.focus({ preventScroll: true });
    viewport.current.closest('section')?.scrollIntoView({ block: 'nearest', behavior: reduced ? 'instant' : 'smooth' });
    onFocused();
  }, [requested, onFocused, reduced]);

  function focusPage() {
    viewport.current?.focus({ preventScroll: true });
  }
  function go(next: number) {
    if (next === current || next < 1 || (pages && next > pages)) return;
    // Chromium moves focus to <body> if a focused button becomes disabled.
    // Hand it back to the page before a boundary or a retry removes the control.
    const active = document.activeElement;
    if ((next === 1 && active === previousButton.current) ||
        (next === pages && active === nextButton.current) ||
        (failed && viewport.current?.contains(active))) {
      focusPage();
    }
    setFrame(null);
    setFailed(false);
    setPage(next);
  }
  function toggleOutput(next: boolean) {
    rememberScroll();
    setFrame(null);
    setFailed(false);
    setPage(positions.current[next ? 'translation' : 'original'].page);
    setOutput(next);
  }
  function onKeyDown(event: KeyboardEvent) {
    if (event.altKey || event.metaKey || event.ctrlKey || event.shiftKey || !pages ||
        event.nativeEvent.isComposing || (event.target as HTMLElement).closest('input,textarea,select,[contenteditable]')) return;
    if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
    event.preventDefault();
    go(current + (event.key === 'ArrowLeft' ? -1 : 1));
  }

  const fitLabel = fitWidth ? '适合整页' : '适合宽度';
  const loading = valid && !frame && !failed;
  const reader = <div className="pdf-reader" data-expanded={expanded} onKeyDown={onKeyDown}>
    <div className="reader-toolbar">
      <h2 className="flex min-w-0 items-center gap-2 text-sm font-semibold" title={title}>
        <FileText size={16} aria-hidden className="shrink-0 text-text-secondary"/>
        <span className="truncate">{title}</span>
      </h2>
      <div className="flex items-center gap-1">
        {canCompare && !missingOriginal &&
          <StretchSwitch className="mr-2 gap-2" checked={translated} onChange={toggleOutput} label="译文"/>}
        <ActionHint label={fitLabel}>
          <Button size="icon" variant="ghost" className="size-9" aria-label={fitLabel} onClick={() => { rememberScroll(); setFitWidth(!fitWidth); }}>
            {fitWidth ? <Minimize2 size={16}/> : <Maximize2 size={16}/>}
          </Button>
        </ActionHint>
        {expanded
          ? <ActionHint label="退出专注预览" shortcut="Esc">
              <Button size="icon" variant="secondary" className="size-9" aria-label="退出专注预览" onClick={() => toggleExpanded(false)}>
                <X size={17}/>
              </Button>
            </ActionHint>
          : <ActionHint label="专注预览">
              <Button ref={expandButton} size="icon" variant="ghost" className="size-9" aria-label="专注预览"
                aria-haspopup="dialog" onClick={() => toggleExpanded(true)}><Expand size={16}/></Button>
            </ActionHint>}
      </div>
    </div>
    <div ref={viewport} role="group" tabIndex={0} aria-busy={loading}
      aria-label={translated ? '译文页面' : '原文页面'} aria-keyshortcuts="ArrowLeft ArrowRight"
      onScroll={rememberScroll}
      className="reading-surface" data-wide={!!(fitWidth && frame && !failed)}>
      {frame && !failed
        ? <img key={version + current} src={frame.image} alt={'PDF 第 ' + current + ' 页'}
            draggable={false} onLoad={restoreScroll} onError={() => {setFrame(null); setFailed(true);}}/>
        : failed
          ? <Alert tone="warning" action={<Button size="sm" variant="secondary" onClick={() => {
              focusPage();
              setRetry(value => value + 1);
            }}>重试预览</Button>}>
              第 {current} 页暂时无法预览。{pages && pages > 1 ? '可以重试或切换页码。' : ''}
            </Alert>
          : <p role="status" className={'text-sm text-text-secondary ' + (loading ? 'reading-delay' : '')}>
              {!valid ? missingOriginal ? '原文不可用，请重新导入 PDF。' : '请选择要预览的文档。'
                : state.ready ? '正在读取预览…' : '等待翻译服务就绪…'}
            </p>}
    </div>
    {failed && !pages && page > 1 && <Button variant="secondary" onClick={() => { focusPage(); go(1); }}>返回首页</Button>}
    {valid && !!pages && <form className="reader-controls" onSubmit={event => {
      event.preventDefault();
      const requested = /^\d+$/.test(pageInput) ? Number(pageInput) : current;
      const next = Math.max(1, Math.min(requested, pages));
      setPageInput(String(next));
      go(next);
    }}>
      <ActionHint label="上一页" shortcut="←">
        <Button ref={previousButton} size="icon" variant="ghost" className="size-9" aria-label="上一页" disabled={current<=1}
          onClick={() => go(current-1)}><ChevronLeft size={16}/></Button>
      </ActionHint>
      <div className="w-16 shrink-0">
        <Input className="h-8 px-1 text-center tabular-nums" aria-label="预览页码" inputMode="numeric"
          maxLength={6} value={pageInput} onFocus={event => event.target.select()}
          onChange={event => setPageInput(event.target.value)}/>
      </div>
      <span className="whitespace-nowrap text-sm tabular-nums text-text-secondary">/ {pages}</span>
      <Button type="submit" size="sm" variant="secondary">跳转</Button>
      <ActionHint label="下一页" shortcut="→">
        <Button ref={nextButton} size="icon" variant="ghost" className="size-9" aria-label="下一页" disabled={current>=pages}
          onClick={() => go(current+1)}><ChevronRight size={16}/></Button>
      </ActionHint>
      <span role="status" className="sr-only">{translated?'译文':'原文'}第 {current} 页，共 {pages} 页</span>
    </form>}
    {!expanded && <Button className="mb-2 min-[900px]:hidden" size="sm" variant="ghost" onClick={() => {
      const options=document.getElementById('translation-options');
      options?.focus({preventScroll:true});
      options?.scrollIntoView({behavior: reduced?'instant':'smooth', block:'start'});
    }}>返回翻译设置</Button>}
  </div>;

  return <Tooltip.Provider delay={420} closeDelay={50}>
  <section className="workspace-card reader-card" aria-label="文档预览">
    {!expanded && reader}
    <Dialog.Root open={expanded} onOpenChange={toggleExpanded}>
      <Dialog.Portal>
        <Dialog.Backdrop className="reader-backdrop"/>
        <Dialog.Popup className="reader-dialog" aria-label="专注预览" initialFocus={viewport} finalFocus={expandButton}>
          {expanded && reader}
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  </section></Tooltip.Provider>;
}
