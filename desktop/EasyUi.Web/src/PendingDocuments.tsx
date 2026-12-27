import { useCallback, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import { defaultRangeExtractor, useVirtualizer, type Range } from '@tanstack/react-virtual';
import { FileText, Search, Trash2 } from 'lucide-react';
import type { State } from './bridge';
import { Button } from './components/ui/Button';
import { Input } from './components/ui/Form';

const rowHeight = 36;
const visibleRows = 7;

export default function PendingDocuments({ files, selected, busy, select, remove }: {
  files: State['files'];
  selected: string | null;
  busy: boolean;
  select: (id: string) => void;
  remove: (id: string) => void;
}) {
  const viewport = useRef<HTMLDivElement>(null);
  const [query, setQuery] = useState('');
  // Once used, keep the filter while there are files to choose between.
  // Hiding it on blur can move a row between pointer-down and pointer-up.
  const [keepSearch, setKeepSearch] = useState(false);
  const showSearch = files.length > visibleRows || !!query || (keepSearch && files.length > 1);
  const searchFocused = useRef(false);
  const [focused, setFocused] = useState<string>();
  const search = query.trim().toLowerCase();
  const rows = useMemo(() => !search ? files : files.filter(file =>
    file.filename.toLowerCase().includes(search)), [files, search]);
  const active = rows.findIndex(row => row.id === selected);
  const focusedIndex = rows.findIndex(row => row.id === focused);
  // Keep a keyboard-focused row mounted even when the user scrolls past it.
  const rangeExtractor = useCallback((range: Range) => {
    const indices = defaultRangeExtractor(range);
    if (focusedIndex >= 0 && !indices.includes(focusedIndex)) {
      indices.push(focusedIndex);
      indices.sort((a, b) => a - b);
    }
    return indices;
  }, [focusedIndex]);
  const virtual = useVirtualizer<HTMLDivElement, HTMLLIElement>({
    count: rows.length,
    getScrollElement: () => viewport.current,
    estimateSize: () => rowHeight,
    getItemKey: useCallback((index: number) => rows[index].id, [rows]),
    rangeExtractor,
    overscan: 3,
    initialRect: { width: 270, height: visibleRows * rowHeight },
  });
  useLayoutEffect(() => {
    if (active >= 0) virtual.scrollToIndex(active, { align: 'auto' });
    else virtual.scrollToOffset(0);
  }, [active, search, virtual]);

  // One preview/remove pair participates in Tab navigation. Arrow keys, Home
  // and End move within the list without requiring hundreds of Tab presses.
  const visible = virtual.getVirtualItems();
  useLayoutEffect(() => {
    // After a zero-result filter, wait for the virtualizer to mount the row.
    if (showSearch || !searchFocused.current || !visible.length) return;
    searchFocused.current = false;
    if (document.activeElement === document.body)
      viewport.current?.querySelector<HTMLButtonElement>('[data-action=preview]')?.focus();
  }, [showSearch, visible.length]);
  const start = virtual.range?.startIndex ?? 0;
  const end = virtual.range?.endIndex ?? start;
  const keyboardRow = focusedIndex >= 0 ? focusedIndex : active >= start && active <= end ? active : start;
  const restore = useRef<{ id:string; index:number } | null>(null);
  useLayoutEffect(() => {
    const pending = restore.current;
    if (!pending || files.some(file => file.id === pending.id)) return;
    restore.current = null;
    // A delayed host reply must not move focus away from a new interaction.
    if (document.activeElement !== document.body) return;
    const index = Math.min(pending.index, rows.length - 1);
    if (index < 0) {
      viewport.current?.closest('section')?.querySelector('input')?.focus();
      return;
    }
    virtual.scrollToIndex(index, {align:'auto'});
    requestAnimationFrame(() => {
      if (document.activeElement === document.body)
        viewport.current?.querySelector<HTMLButtonElement>('[data-index="' + index + '"] [data-action=preview]')?.focus();
    });
  }, [files, rows, virtual]);

  function navigate(event: KeyboardEvent<HTMLLIElement>, index: number) {
    if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    const next = { ArrowDown: index + 1, ArrowUp: index - 1, Home: 0, End: rows.length - 1 }[event.key];
    if (next === undefined) return;
    event.preventDefault();
    if (!rows[next]) return;
    const indexId = rows[next].id;
    const origin = event.target as HTMLElement;
    const action = origin.closest('button')?.dataset.action;
    virtual.scrollToIndex(next, { align: 'auto' });
    setFocused(indexId);
    requestAnimationFrame(() => {
      if (document.activeElement !== origin && document.activeElement !== document.body) return;
      const element = viewport.current?.querySelector<HTMLElement>('[data-index="' + next + '"]');
      if (element?.dataset.id === indexId) {
        element.querySelector<HTMLButtonElement>(action === 'remove' ? '[data-action=remove]' : '[data-action=preview]')?.focus();
      }
    });
  }

  return <>
    {showSearch && <>
      <Input aria-label="搜索待译文件" placeholder="搜索待译文件" type="search" value={query} className="h-9"
        leftIcon={<Search size={14}/>} onChange={event => setQuery(event.target.value)}
        onFocus={() => { searchFocused.current = true; setKeepSearch(true); }}
        onBlur={() => { searchFocused.current = false; }}
        onKeyDown={event => {
          if(event.nativeEvent.isComposing) return;
          if(event.key==='Escape')setQuery('');
          if(event.key==='Enter'&&rows.length===1)select(rows[0].id);
        }}/>
      {search && <p role="status" className="text-xs text-text-secondary">
        {rows.length ? '匹配 ' + rows.length + ' 份' : '未找到匹配文件'}，提交时仍翻译全部 {files.length} 份。
      </p>}
    </>}
    <div ref={viewport} className="pending-list min-w-0 overflow-x-hidden overflow-y-auto"
      style={{ height: Math.min(visibleRows, rows.length) * rowHeight }}
      onBlur={event => { if (!event.currentTarget.contains(event.relatedTarget)) setFocused(undefined); }}>
      <ul className="relative" style={{ height: virtual.getTotalSize() }} aria-label="待译文件列表" aria-description="使用上下方向键、Home 或 End 在文件间移动">
        {visible.map(({ index, start, size }) => {
          const file = rows[index];
          const current = selected === file.id;
          return <li key={file.id} data-index={index} data-id={file.id} aria-setsize={rows.length} aria-posinset={index+1}
            className="absolute inset-x-0 flex items-center gap-1" style={{ top: start, height: size }}
            onFocus={() => setFocused(file.id)} onKeyDown={event => navigate(event, index)}>
            <Button size="sm" tabIndex={index===keyboardRow ? 0 : -1} data-action="preview" variant={current ? 'secondary' : 'ghost'}
              leftIcon={<FileText size={15}/>} rightIcon={<span className="whitespace-nowrap text-xs text-text-muted">{file.pages} 页</span>}
              className="min-w-0 flex-1 justify-start gap-2 [&>span:nth-child(2)]:min-w-0 [&>span:nth-child(2)]:flex-1 [&>span:nth-child(2)]:truncate [&>span:nth-child(2)]:text-left"
              aria-pressed={current} aria-label={'预览 '+file.filename} title={file.filename} onClick={() => select(file.id)}>
              {file.filename}
            </Button>
            <Button size="icon" tabIndex={index===keyboardRow ? 0 : -1} data-action="remove" variant="ghost" className="size-7 shrink-0 hover:text-rose-600"
              aria-label={'移除 '+file.filename} title={'移除 '+file.filename}
              disabled={busy} onClick={() => {restore.current={id:file.id,index}; remove(file.id);}}><Trash2 size={13}/></Button>
          </li>;
        })}
      </ul>
    </div>
  </>;
}
