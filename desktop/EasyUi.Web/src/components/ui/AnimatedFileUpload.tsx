'use client';

import React, { useState, useRef, useCallback } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import {
  Upload,
  File as FileIcon,
  Check,
  AlertCircle,
  X,
  RotateCcw,
  FileText,
  Image as ImageIcon,
  Film,
  Music,
  Archive,
  Code
} from 'lucide-react';
import { cn } from '../../lib/utils';
import { motionTransitions } from '../../lib/motion-tokens';

export type FileUploadStatus = 'queued' | 'uploading' | 'processing' | 'complete' | 'error';

export interface UploadFileItem {
  id: string;
  name: string;
  size: number;
  type: string;
  progress: number;
  status: FileUploadStatus;
  errorMessage?: string;
  rawFile?: File;
}

export interface AnimatedFileUploadProps {
  /** Allow multiple files selection and upload */
  multiple?: boolean;
  /** Accepted MIME types or extensions (e.g., "image/*,application/pdf" or [".png", ".jpg"]) */
  accept?: string | string[];
  /** Maximum file size in bytes (e.g., 10 * 1024 * 1024 for 10MB) */
  maxSize?: number;
  /** Maximum number of files allowed when multiple is true */
  maxFiles?: number;
  /** Custom label for primary drop title */
  dropTitle?: string;
  dropIcon?: React.ReactNode;
  /** Custom label for secondary browse action */
  dropSubtitle?: React.ReactNode;
  dragTitle?: string;
  shortcut?: string;
  /** Layout mode: standard full-size or compact inline */
  variant?: 'standard' | 'compact';
  /** Disabled state */
  disabled?: boolean;
  /** Initial files list for controlled or default showcase */
  initialFiles?: UploadFileItem[];
  /** Callback fired when files are dropped or selected */
  onFilesSelected?: (files: File[]) => void;
  /** Native hosts can validate a whole batch and own its progress and errors. */
  onBatch?: (files: File[]) => void;
  onRemove?: (id: string) => void;
  renderFileDetail?: (item: UploadFileItem) => React.ReactNode;
  /** Display completed imports in the document list supplied by the host. */
  externalCompletedList?: boolean;
  /** Callback fired when a file upload completes */
  onUploadComplete?: (file: UploadFileItem) => void;
  /** Custom upload simulation or upload handler returning a promise */
  uploadHandler?: (
    file: UploadFileItem,
    onProgress: (progress: number) => void
  ) => Promise<void>;
  /** Custom class name */
  className?: string;
}

const formatFileSize = (bytes: number): string => {
  if (bytes === 0) return '0 B';
  const k = 1024;
  const sizes = ['B', 'KB', 'MB', 'GB'];
  const i = Math.floor(Math.log(bytes) / Math.log(k));
  return `${parseFloat((bytes / Math.pow(k, i)).toFixed(1))} ${sizes[i]}`;
};

const getFileIcon = (fileName: string, mimeType: string) => {
  const ext = fileName.split('.').pop()?.toLowerCase() || '';
  if (mimeType.startsWith('image/') || ['jpg', 'jpeg', 'png', 'svg', 'webp', 'gif'].includes(ext)) {
    return ImageIcon;
  }
  if (mimeType.startsWith('video/') || ['mp4', 'mov', 'webm', 'mkv'].includes(ext)) {
    return Film;
  }
  if (mimeType.startsWith('audio/') || ['mp3', 'wav', 'ogg', 'flac'].includes(ext)) {
    return Music;
  }
  if (['zip', 'rar', 'tar', 'gz', '7z'].includes(ext)) {
    return Archive;
  }
  if (['ts', 'tsx', 'js', 'jsx', 'json', 'html', 'css', 'py', 'rs', 'go'].includes(ext)) {
    return Code;
  }
  if (['pdf', 'doc', 'docx', 'txt', 'md'].includes(ext)) {
    return FileText;
  }
  return FileIcon;
};

export const AnimatedFileUpload: React.FC<AnimatedFileUploadProps> = ({
  multiple = true,
  accept,
  maxSize = 25 * 1024 * 1024, // 25MB default
  maxFiles = 10,
  dropTitle = 'Drop files here',
  dropIcon,
  dropSubtitle = 'or browse from your device',
  dragTitle,
  shortcut,
  variant = 'standard',
  disabled = false,
  initialFiles,
  onFilesSelected,
  onBatch,
  onRemove,
  renderFileDetail,
  externalCompletedList = false,
  onUploadComplete,
  uploadHandler,
  className,
}) => {
  const [isDragOver, setIsDragOver] = useState(false);
  const [files, setFiles] = useState<UploadFileItem[]>(initialFiles || []);
  const inputRef = useRef<HTMLInputElement>(null);

  const acceptString = Array.isArray(accept) ? accept.join(',') : accept;

  const simulateUpload = useCallback(
    (fileItem: UploadFileItem) => {
      let currentProgress = 0;
      const interval = setInterval(() => {
        currentProgress += Math.floor(Math.random() * 18) + 12;
        if (currentProgress >= 90 && currentProgress < 100) {
          setFiles((prev) =>
            prev.map((f) =>
              f.id === fileItem.id
                ? { ...f, progress: 92, status: 'processing' }
                : f
            )
          );
        } else if (currentProgress >= 100) {
          clearInterval(interval);
          setFiles((prev) =>
            prev.map((f) => {
              if (f.id === fileItem.id) {
                const updated = { ...f, progress: 100, status: 'complete' as const };
                onUploadComplete?.(updated);
                return updated;
              }
              return f;
            })
          );
        } else {
          setFiles((prev) =>
            prev.map((f) =>
              f.id === fileItem.id
                ? { ...f, progress: currentProgress, status: 'uploading' }
                : f
            )
          );
        }
      }, 180);
    },
    [onUploadComplete]
  );

  const processIncomingFiles = useCallback(
    (incoming: File[]) => {
      if (disabled) return;
      if (onBatch) return onBatch(incoming);
      const validFiles: UploadFileItem[] = [];

      incoming.forEach((file) => {
        const id = `${file.name}-${Date.now()}-${Math.random().toString(36).substring(2, 7)}`;
        const isOverSize = maxSize && file.size > maxSize;

        if (isOverSize) {
          validFiles.push({
            id,
            name: file.name,
            size: file.size,
            type: file.type,
            progress: 0,
            status: 'error',
            errorMessage: `File exceeds maximum allowed size (${formatFileSize(maxSize)})`,
            rawFile: file,
          });
        } else {
          const item: UploadFileItem = {
            id,
            name: file.name,
            size: file.size,
            type: file.type,
            progress: 0,
            status: 'uploading',
            rawFile: file,
          };
          validFiles.push(item);
        }
      });

      setFiles((prev) => {
        const combined = multiple ? [...validFiles, ...prev] : validFiles;
        return combined.slice(0, maxFiles);
      });

      onFilesSelected?.(incoming);

      // Start processing/uploading valid files
      validFiles.forEach((fileItem) => {
        if (fileItem.status !== 'error') {
          if (uploadHandler) {
            uploadHandler(fileItem, (progress) => {
              setFiles((prev) =>
                prev.map((f) =>
                  f.id === fileItem.id ? { ...f, progress } : f
                )
              );
            })
              .then(() => {
                setFiles((prev) => externalCompletedList ? prev.filter(f=>f.id!==fileItem.id) :
                  prev.map((f) =>
                    f.id === fileItem.id
                      ? { ...f, progress: 100, status: 'complete' }
                      : f
                  )
                );
                onUploadComplete?.(fileItem);
              })
              .catch((err) => {
                setFiles((prev) =>
                  prev.map((f) =>
                    f.id === fileItem.id
                      ? {
                          ...f,
                          status: 'error',
                          errorMessage: err?.message || 'Upload failed',
                        }
                      : f
                  )
                );
              });
          } else {
            simulateUpload(fileItem);
          }
        }
      });
    },
    [disabled, maxSize, multiple, maxFiles, onBatch, onFilesSelected, onUploadComplete, uploadHandler, simulateUpload, externalCompletedList]
  );

  React.useEffect(() => {
    if (disabled) setIsDragOver(false);
  }, [disabled]);

  const handleDragOver = (e: React.DragEvent) => {
    e.preventDefault();
    e.stopPropagation();
    if (disabled || !e.dataTransfer.types.includes('Files')) {
      e.dataTransfer.dropEffect = 'none';
      return;
    }
    e.dataTransfer.dropEffect = 'copy';
    if (!isDragOver) {
      setIsDragOver(true);
    }
  };

  const handleDragLeave = (e: React.DragEvent) => {
    e.preventDefault();
    e.stopPropagation();
    if (e.relatedTarget instanceof Node && e.currentTarget.contains(e.relatedTarget)) return;
    setIsDragOver(false);
  };

  const handleDrop = (e: React.DragEvent) => {
    e.preventDefault();
    e.stopPropagation();
    setIsDragOver(false);
    if (disabled) return;

    if (e.dataTransfer.files && e.dataTransfer.files.length > 0) {
      const droppedFiles = Array.from(e.dataTransfer.files);
      processIncomingFiles(multiple ? droppedFiles : [droppedFiles[0]]);
    }
  };

  const handleFileInputChange = (e: React.ChangeEvent<HTMLInputElement>) => {
    if (e.target.files && e.target.files.length > 0) {
      const selected = Array.from(e.target.files);
      processIncomingFiles(multiple ? selected : [selected[0]]);
      if (inputRef.current) {
        inputRef.current.value = '';
      }
    }
  };

  const handleRemoveFile = (id: string) => {
    onRemove?.(id);
    setFiles((prev) => prev.filter((f) => f.id !== id));
  };

  const handleRetryFile = (fileItem: UploadFileItem) => {
    setFiles((prev) =>
      prev.map((f) =>
        f.id === fileItem.id
          ? { ...f, progress: 0, status: 'uploading', errorMessage: undefined }
          : f
      )
    );
    if (uploadHandler) {
      uploadHandler(fileItem, (progress) => {
        setFiles((prev) =>
          prev.map((f) => (f.id === fileItem.id ? { ...f, progress } : f))
        );
      })
        .then(() => {
          setFiles((prev) => externalCompletedList ? prev.filter(f=>f.id!==fileItem.id) :
            prev.map((f) =>
              f.id === fileItem.id
                ? { ...f, progress: 100, status: 'complete' }
                : f
            )
          );
        })
        .catch((err) => {
          setFiles((prev) =>
            prev.map((f) =>
              f.id === fileItem.id
                ? { ...f, status: 'error', errorMessage: err?.message || 'Upload failed' }
                : f
            )
          );
        });
    } else {
      simulateUpload(fileItem);
    }
  };

  const isCompact = variant === 'compact';
  const displayedFiles = externalCompletedList ? files.filter(file => file.status !== 'complete') : files;

  return (
    <div className={cn('w-full select-none font-sans', className)}>
      <input
        ref={inputRef}
        type="file"
        multiple={multiple}
        accept={acceptString}
        onChange={handleFileInputChange}
        disabled={disabled}
        className="hidden"
        aria-label="导入 PDF"
      />

      {/* Drop Zone Box */}
      <motion.div
        onDragOver={handleDragOver}
        onDragLeave={handleDragLeave}
        onDrop={handleDrop}
        onClick={() => !disabled && inputRef.current?.click()}
        onKeyDown={(e) => {
          if ((e.key === 'Enter' || e.key === ' ') && !disabled) {
            e.preventDefault();
            if (!e.repeat) inputRef.current?.click();
          }
        }}
        tabIndex={disabled ? -1 : 0}
        role="button"
        aria-disabled={disabled}
        aria-keyshortcuts={shortcut}
        data-drop-zone={variant}
        data-dragging={isDragOver && !disabled ? '' : undefined}
        animate={{
          scale: isDragOver ? 1.004 : 1,
        }}
        transition={motionTransitions.springSnappy}
        className={cn(
          'relative flex flex-col items-center justify-center text-center cursor-pointer border border-dashed rounded-xl transition-colors focus-ring',
          isDragOver ? 'border-accent-blue bg-surface-hover' : 'border-border bg-surface-raised hover:bg-surface-hover',
          isCompact ? 'flex-row gap-2 px-3 py-2' : 'gap-2 px-5 py-6 min-h-[250px]',
          disabled && 'opacity-40 cursor-not-allowed border-solid'
        )}
      >
        <motion.div
          animate={{
            y: isDragOver ? -3 : 0,
            scale: isDragOver ? 1.08 : 1,
          }}
          transition={motionTransitions.springSnappy}
          className={cn('grid place-items-center text-text-secondary', isCompact ? 'size-5' : dropIcon ? 'mb-2' : 'size-16 rounded-2xl border border-white/80 bg-white/85 mb-3 shadow-sm dark:border-white/15 dark:bg-slate-800')}
        >
          {dropIcon ?? <Upload className={cn('w-5 h-5 transition-colors', isDragOver ? 'text-text-primary' : 'text-text-subtle')} />}
        </motion.div>

        <div className="space-y-1">
          <p className={cn('font-medium text-text-primary', isCompact ? 'text-sm' : 'text-lg')}>{isDragOver && dragTitle ? dragTitle : dropTitle}</p>
          {(dropSubtitle || Boolean(maxSize)) && <p className="text-xs text-text-secondary">
            {dropSubtitle}{' '}
            {Boolean(maxSize) && (
              <span className="text-text-subtle">
                (up to {formatFileSize(maxSize)})
              </span>
            )}
          </p>}
        </div>
      </motion.div>

      {/* Uploading / Uploaded Files List */}
      <AnimatePresence mode="popLayout">
        {displayedFiles.length > 0 && (
          <motion.div
            initial={{ opacity: 0, y: 8 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: 8 }}
            transition={motionTransitions.springGentle}
            className="mt-4 space-y-2"
          >
            {!externalCompletedList && <div className="flex items-center justify-between px-1 text-[11px] font-mono text-text-subtle uppercase tracking-wider">
              <span>已选文件 ({files.length})</span>
              {files.some((f) => f.status === 'complete') && (
                <button
                  type="button"
                  onClick={() => {
                    files.filter(file=>file.status==='complete').forEach(file=>onRemove?.(file.id));
                    setFiles((prev) => prev.filter((f) => f.status !== 'complete'));
                  }}
                  disabled={disabled}
                  className="hover:text-text-secondary transition-colors focus-ring rounded cursor-pointer"
                >
                  移除已导入文件
                </button>
              )}
            </div>}

            <div className="space-y-2">
              {displayedFiles.map((file) => {
                const IconComponent = getFileIcon(file.name, file.type);
                const isComplete = file.status === 'complete';
                const isError = file.status === 'error';
                const isProcessing = file.status === 'processing';
                const isUploading = file.status === 'uploading';

                return (
                  <motion.div
                    key={file.id}
                    layout
                    initial={{ opacity: 0, y: 10, scale: 0.98 }}
                    animate={{ opacity: 1, y: 0, scale: 1 }}
                    exit={{ opacity: 0, scale: 0.95, transition: { duration: 0.15 } }}
                    transition={motionTransitions.springGentle}
                    className={cn(
                      'relative overflow-hidden rounded-xl border p-3 sm:p-3.5 bg-surface transition-colors',
                      isError
                        ? 'border-rose-500/30 bg-rose-500/5'
                        : isComplete
                        ? 'border-emerald-500/30 bg-emerald-500/5'
                        : 'border-border'
                    )}
                  >
                    <div className="flex items-center gap-3 relative z-10">
                      {/* File Type Icon */}
                      <div
                        className={cn(
                          'w-8 h-8 rounded-lg flex items-center justify-center shrink-0 border',
                          isError
                            ? 'bg-rose-500/10 border-rose-500/30 text-rose-400'
                            : isComplete
                            ? 'bg-emerald-500/10 border-emerald-500/30 text-emerald-400'
                            : 'bg-surface-raised border-border text-text-secondary'
                        )}
                      >
                        <IconComponent className="w-4 h-4" />
                      </div>

                      {/* File Metadata */}
                      <div className="flex-1 min-w-0">
                        <div className="flex items-center justify-between gap-2">
                          <p className="text-xs font-medium text-text-primary truncate">
                            {file.name}
                          </p>
                          <span className="text-[10px] font-mono text-text-subtle shrink-0">
                            {renderFileDetail?.(file) ?? formatFileSize(file.size)}
                          </span>
                        </div>

                        {/* Status line */}
                        <div className="flex items-center justify-between text-[11px] mt-1">
                          {isError ? (
                            <span className="text-rose-400 flex items-center gap-1">
                              <AlertCircle className="w-3 h-3 shrink-0" />
                              <span className="truncate">{file.errorMessage || 'Upload failed'}</span>
                            </span>
                          ) : isComplete ? (
                            <span className="text-emerald-400 flex items-center gap-1">
                              <Check className="w-3 h-3 shrink-0" />
                              <span>已就绪</span>
                            </span>
                          ) : isProcessing ? (
                            <span className="text-text-secondary flex items-center gap-1.5 font-mono text-[10px]">
                              <span className="w-1.5 h-1.5 rounded-full bg-white/70 animate-pulse" />
                              正在处理…
                            </span>
                          ) : (
                            <span className="text-text-subtle font-mono text-[10px]">
                              正在导入 {file.progress}%
                            </span>
                          )}
                        </div>
                      </div>

                      {/* Action buttons */}
                      <div className="flex items-center gap-1 shrink-0">
                        {isError && (
                          <button
                            type="button"
                            onClick={() => handleRetryFile(file)}
                            className="p-1 rounded-md text-text-subtle hover:text-white hover:bg-surface-raised transition-colors focus-ring cursor-pointer"
                            title="Retry upload"
                            aria-label={`Retry uploading ${file.name}`}
                          >
                            <RotateCcw className="w-3.5 h-3.5" />
                          </button>
                        )}
                        <button
                          type="button"
                          onClick={() => handleRemoveFile(file.id)}
                          disabled={disabled || isUploading || isProcessing}
                          className="p-1 rounded-md text-text-subtle hover:text-text-primary hover:bg-surface-raised transition-colors focus-ring cursor-pointer"
                          title="移除文件"
                          aria-label={`移除 ${file.name}`}
                        >
                          <X className="w-3.5 h-3.5" />
                        </button>
                      </div>
                    </div>

                    {/* Progress Bar (at the bottom) */}
                    {(isUploading || isProcessing) && (
                      <div className="absolute bottom-0 left-0 right-0 h-[2px] bg-surface-raised">
                        <motion.div
                          className="h-full bg-[#FAFAFA]"
                          initial={{ width: '0%' }}
                          animate={{ width: `${file.progress}%` }}
                          transition={{ duration: 0.15, ease: 'easeOut' }}
                        />
                      </div>
                    )}
                  </motion.div>
                );
              })}
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
};
