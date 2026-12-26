# 单页讲义的桌面后台内存对照

在 Linux x86-64 上依次运行 800c09e 的桌面控制服务和待测 Rust 发布版。两次均使用本机独立的固定译文进程。它按 `tests/native/handout/zh.json` 回答 Ollama 兼容的 HTTP 请求，保留公式占位符，拒收服务商密钥。测试仍会实际解析 PDF、检测页面布局、排版、嵌入字体和输出文件。固定文本适合比较处理同一份文档时的后台开销，无法衡量语言模型质量或远程服务延迟。

## 准备

从仓库根目录运行。使用配置好旧版依赖、BabelDOC 0.6.2、PyMuPDF、psutil 的 Python 3.12 虚拟环境。旧版需要原仓库对应的 800c09e Git 对象和 Rust 工具链。已有 `rust-legacy-reference.py` 产生的基线目录时可直接复用。

```bash
python -B tests/native/rust-legacy-reference.py .local/desktop-reference --offline
mkdir -p .local/desktop-handout
pdflatex -halt-on-error -interaction=nonstopmode \
  -output-directory=.local/desktop-handout tests/native/handout/averaging.tex
```

旧版沿用该提交原有的 13 个 BabelDOC 补丁及原生辅助库。基线工具为 Linux 编译同一套辅助代码，放宽操作系统加载判断，缺失 Windows 专用句柄导出时采用旧程序已有的复制方法。两版均选择原生支持、无需凭据的 Ollama，避开旧版仅限 Windows 的 DPAPI 凭据存储。私有桌面 API 的一次性认证令牌仍正常启用。

## 运行

把下方三个变量指向 Rust 的 Linux 发布可执行文件、只包含测试资源的用户目录、与该版本配套的 ONNX Runtime 动态库。用户目录中的 `.cache/babeldoc` 须有旧版 `assets.lock.json` 所列 182 个文件。每次仅复制这些资源到新的临时目录，不复用用户配置、译文缓存或历史记录。程序配套目录能定位运行库时可省略 `--ort`。请使用新的输出目录。

```bash
python -I -B tests/native/rust-desktop-flow.py \
  --bin "$SERVICE" --ort "$PDF2ZH_ORT_DYLIB" \
  --legacy-root .local/desktop-reference --assets-home "$BHOME" \
  --pdf .local/desktop-handout/averaging.pdf --out .local/desktop-flow-1
```

两个控制服务依次接收相同的 HTTP 操作。校验离线资源后，上传第 1 页所在的整份单页文档，预览原文，提交英译简中任务，轮询任务完成，分别预览并下载单语和双语 PDF。任务采用节能档、两条计算线程、每秒两次请求、最多四个并发请求，开启表格文字翻译，关闭自动提词、水印及译文缓存。旧版 HTTP 设置不提供关闭缓存开关，因此双方使用相同的初始 TOML，并从各自的任务快照复核最终参数。

成功时 `result.json` 记录所用二进制和输入的 SHA-256、参数、回环请求数、命中的原文片段数、下载文件摘要及各进程的内存数据。两版均须命中参考表的全部 17 个文本片段。两版的段落切分和公式编号可能不同。只包含公式、单位等不在参考表内的片段保留原样，并计入 `unchanged_other`。下载副本和自动保存副本须与各自任务回执的 SHA-256 一致。PyMuPDF 在两次服务都退出后独立检查页数、纸张尺寸、译文中的中文和占位符残留。每版的 `samples.csv`、`mono.pdf` 和 `dual.pdf` 供复查。

## 独立核对采样与输出

使用同一份输入 PDF，运行以下命令。核对脚本从各进程的 CSV 行重算共享页分摊后的峰值和采样间隔，检查两种输出文件的哈希、页数和中文字符数，再按 144 dpi 对照单语页中的三个公式、两个数据列和曲线图。区域取自 [areas.json](handout/areas.json)，适用于随附 LaTeX 样例及其既定版面。

~~~bash
python -I -B tests/native/rust-desktop-audit.py .local/desktop-flow-1 \
  .local/desktop-handout/averaging.pdf > .local/desktop-audit.json
~~~

## 如何解读

- 只统计每个控制服务和其后代进程，包括单独的文档工作进程、上传检查和预览进程。HTTP 客户端、独立固定译文服务、Windows 窗口、WebView2 和外部浏览器均不计入。该结果仅覆盖此 Linux 单页处理流程。
- CSV 数字以字节为单位。按相同 `sample` 分组并求和，再取最大值，即 `observed_tree_peak`。RSS 对多个进程映射的同一页可能重复计数。PSS 把共享页分摊给所有映射进程，也会受系统中其他程序影响。两项独立取峰值。各进程的 `hwm` 来自内核 `VmHWM`，出现时间可能不同，不能直接相加。
- Linux 的 `/proc/PID/smaps_rollup` 逐进程读取，采样并非原子快照。常规最小目标间隔为 40 毫秒，上传和预览时为 25 毫秒。为了降低采样器开销，翻译期间每轮额外让出最多 0.5 秒，到达 99% 时每轮让出 1.5 秒。切换阶段会立即唤醒采样器。负载较高时以 CSV 中的实际时间和 `scan_ms` 为准，短暂峰值或短生命周期辅助进程可能漏采。脚本记录了跨退出时跳过的采样和最长间隔。
- 优先从每个线程的 `/proc/PID/task/TID/children` 找出后代。缺少该接口时扫描 `/proc`，每次重新核对新进程和目标进程的父子关系，最多缓存 1 秒的无关 PID。若缓存期间恰好重用了无关 PID，可能暂时漏采该新进程。
- 默认先测旧版。可加 `--rust-first` 并改用新目录复跑，观察执行顺序和文件系统缓存的影响。处理时间包含系统调度影响，避免用高负载时的单次结果推断性能。
