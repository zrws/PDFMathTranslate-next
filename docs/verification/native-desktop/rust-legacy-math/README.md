# 旧版 TeX 论文翻译实测 · 2026-12-12

Windows x64，Rust 桌面预览版，BabelDOC 0.6.2，Python 3.12.13，PyMuPDF 1.25.2，ONNX Runtime 1.31.1。对照为本地 b82168f 预览版。原文、模型、明文翻译缓存和输出 PDF 只留在本地。计数、文件校验值和分段计时见 [measurements.json](measurements.json)。

## 论文与排版

|来源|页数|数学字形总数|原版未保留|新版未保留|检查区域|
|---|---:|---:|---:|---:|---|
|[1999 · Advanced Determinant Calculus](https://arxiv.org/abs/math/9902004)|67|12,776|715|0|第 26 页两组矩阵|
|[2002 · Warnaar 猜想的求和公式](https://arxiv.org/abs/math/0209272)|9|3,301|41|0|第 7 页式（13）|
|[2003 · Jacobi 三重积恒等式推广](https://arxiv.org/abs/math/0302270)|14|3,566|62|0|第 8 页式（5.1）|

以上为 arXiv 当前提供的电子版，保留 TeX 数学字体。年份取论文年份，文件曾重新生成。对照测试按页统计指定数学字体、字符码、字形编号及数量，空间位置另测。818 个差异来自数学字体内的逗号和点号，包括符号换字体的情形。新版未见多余数学字形。四个固定区域用 216 DPI 灰度渲染，第一组矩阵的像素差异由 4,295 降到 0，另外三处前后均为 0。第一组矩阵原先被检测成表格，最后一行的数字和括号被重新排版。现在额外要求 TeX 扩展字体、两侧全高括号、内部数学字符及无普通字母单元格，满足条件才重分类。

90 页输出都检出汉字。使用本地 [OPUS-MT](https://huggingface.co/Xenova/opus-mt-en-zh) 量化模型离线英译中，保留公式标记，按标记分段翻译。首轮实际执行模型推理，后续复用片段。阅读版对题名、姓名、部分术语和少量句子做了校正，性能对照不使用这些校正。小模型对数学语义、缩写和跨公式句子仍有误译。逐页字形清点和四个固定区域的检查不证明每个行内公式的位置、正文语义或扫描件质量。未向第三方渠道发送论文。

## 性能与测试条件

|同一最终预览版，译文片段已缓存|跳过版面缓存|复用版面缓存|
|---|---:|---:|
|9 页整篇|47.98 s|27.32 s|
|14 页整篇|54.57 s|24.37 s|
|合计|102.55 s|51.70 s|
|其中 LayoutParser.process 合计|48.53 s|0.88 s|

按 9 页复用、9 页跳过、14 页跳过、14 页复用的顺序连续运行，单次样本。两边均复用 775 个片段，无新增推理。计时从创建单篇配置到写出 PDF 并逐页提取文本，不含进程启动和模型加载。两组 23 页逐页 72 DPI 灰度渲染内容相同。实测重译耗时降低 49.6%。机器上有其他活动，早期开发版同类测试为 138.25 s 与 59.25 s。首次翻译仍受模型推理限制，67 页论文首轮翻译阶段约 1,002 s，未做首次翻译整体提速的推断。

单测 67 页渲染及模型检测框，缓存从空到命中，198.71 s 与 1.78 s，检测框散列一致。该测量与翻译同时进行，受系统负载影响。仅缓存经过核验的 CPU 模型及页面 RGB 像素的对应结果，4096 个槽，每槽最多 512 个框。90 页缓存内容 39,624 字节，未计文件系统开销。该缓存不含文本和像素，既有模型翻译缓存另计。

对两篇短论文用 PyMuPDF 提取 42,376 个字符框，固定坐标及输入顺序。预热后分别运行两次 BabelDOC 行聚类流程。原算法平均 2.253 s，Rust 计算核心加 Python 调用平均 0.410 s。1,567 行的成员和顺序逐一相等。这个约 5.5 倍的加速只适用于这一环节。

Rust 新模块 7 项测试、桌面宿主 7 项普通测试及另行执行的工作流测试均通过。Python 92 项回归通过，有一条依赖弃用警告。真实 DLL 测试比对 62 组聚类输入，检查丢失和重复标记、顺序交换、点列、页面变化、损坏缓存和旧路径。桌面工作流用本地模拟渠道，含重启后术语复用、两个渠道、四个任务和六次导出。两次术语提取请求为 1 和 0。模拟渠道验证流程，论文正文来自独立离线模型。

## 如何复测

1. 运行 `build/build-rust.ps1` 生成独立预览版。通过 `build/seed-rust-assets.py` 准备已校验的离线资源。将 HOME、USERPROFILE 和临时目录放在非系统盘的测试目录。使用预览版 Python，并将其 site-packages 加入 PYTHONPATH。测试用 SentencePiece 0.2.3 可放在单独的测试依赖目录。避免安装到产品环境。
2. 设置 `PDFMATH_BENCH_ROOT` 为新建的专用目录。创建 papers 和 models 子目录。将三个 PDF 用上表链接中的数字编号命名，校验值见 JSON。模型版本为 `046f55aec303cdee3e0318604406d4df20f1e8ea`，将 source.spm、vocab.json 及 onnx 目录下的 encoder_model_quantized.onnx 和 decoder_model_merged_quantized.onnx 放入 models。测试工具会在该目录中保留原文和译文片段，仅用于公开样本。模型不随应用分发。
3. 设置 PDF2ZH_LOCAL_THREADS、OMP_NUM_THREADS 和 MKL_NUM_THREADS 为 4，OPENBLAS_NUM_THREADS 为 1。测试桌面轻量保存路径时，设置环境变量 `PDF2ZH_NATIVE_POLICY` 为 `{"local_compute_threads":4,"api_qps_cap":4,"api_inflight_limit":4}`。初版 original 运行未设置这一变量，勿跨两组比较总时间。
4. 用对应版本解释器运行下列脚本。original 使用旧版，其他模式使用新打包版。fill 可独立运行，会填充译文和版面缓存。pair 有新推理时主动失败。复测脚本只生成原始机器翻译。

```text
python -B tests/native/legacy-mt/bench.py original
python -B tests/native/legacy-mt/bench.py fill
python -B tests/native/legacy-mt/bench.py pair
python -B tests/native/legacy-mt/lines.py
python -B tests/native/rust-math-core.py
python -B tests/native/legacy-pdf-audit.py <root>/papers <root>/outputs/fill --strict
```

Rust 负责行聚类计算、公式分隔、标准公式标记解析、矩阵判别及版面缓存。Python/BabelDOC 仍负责文档解析、模型调用、段落处理、排版与 PDF 写出。富文本和非标准占位符沿用原解析器，写回前仍检查公式对象是否缺失或重复。DLL 缺失时保留原处理路径。
